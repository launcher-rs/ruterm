//! 启动前自动数据快照：不依赖用户手工备份。
//!
//! 用户不会在升级前手动备份（也不该要求他们会），所以程序在**任何开库与迁移写入
//! 之前**自动把整个数据目录的顶层文件完整复制一份到 `backups/upgrade-v<版本>-<秒>/`。
//! 只要版本号或数据目录指纹（文件名 / 大小 / 修改时间）与上次快照不同就做一次滚动
//! 快照，成功后才写 `backup-version.txt`；失败只记日志并保留旧标记，下次启动自动重试。
//! 最多保留最近 3 份，避免无限增长。
//!
//! 这样既能覆盖升级迁移，也能覆盖「升级 → 降级使用 → 再升级」这种版本标记相同但
//! 数据已经变化的场景。快照是纯读操作：不打开、不修改任何数据库文件；连同
//! `ruterm.db-wal` / `-shm` 一起复制，恢复时整目录覆盖即可回到快照时的状态。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::paths::StorageMode;

/// 数据目录下的快照根目录。
const BACKUP_DIR: &str = "backups";
/// 已备份状态标记（版本 + 数据指纹，非敏感）。
const VERSION_MARKER: &str = "backup-version.txt";
/// 最多保留几份自动快照。
const MAX_SNAPSHOTS: usize = 3;

/// 版本或数据目录变化时，在任何开库 / 迁移写入前自动快照；无变化直接返回。
pub(crate) fn auto_backup_before_upgrade(mode: &StorageMode, version: &str) -> io::Result<()> {
    let dir = mode.dir();
    let marker = dir.join(VERSION_MARKER);
    let stamp = format!("{version}\n{}", fingerprint(dir)?);
    if std::fs::read_to_string(&marker)
        .ok()
        .is_some_and(|text| text.trim() == stamp)
    {
        return Ok(());
    }
    snapshot(dir, version)?;
    // 只有完整复制成功才写标记；失败时下次启动继续尝试。
    std::fs::write(&marker, stamp)?;
    prune(dir);
    Ok(())
}

/// 数据目录顶层文件的指纹：文件名 + 大小 + 修改时间。快照目录、标记与日志不参与。
fn fingerprint(dir: &Path) -> io::Result<String> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name == BACKUP_DIR || name == VERSION_MARKER || name == "logs" {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_file() {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            entries.push((name, meta.len(), mtime));
        }
    }
    entries.sort();
    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    Ok(format!("{:016x}", hasher.finish()))
}

/// 把 `dir` 下所有顶层文件（含数据库 WAL/SHM 与旧版文件）复制到一份新快照。
/// 中途失败时清掉半成品，绝不留下「看似成功」的残缺备份。
fn snapshot(dir: &Path, version: &str) -> io::Result<PathBuf> {
    let root = dir.join(BACKUP_DIR);
    std::fs::create_dir_all(&root)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut target = root.join(format!("upgrade-v{version}-{stamp}"));
    let mut suffix = 1;
    while target.exists() {
        target = root.join(format!("upgrade-v{version}-{stamp}-{suffix}"));
        suffix += 1;
    }
    std::fs::create_dir(&target)?;

    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // 快照目录自身、版本标记与会话日志不参与备份：
        // 前者会递归膨胀，后者对迁移回退没有意义且可能很大。
        if name == BACKUP_DIR || name == VERSION_MARKER || name == "logs" {
            continue;
        }
        if entry.file_type()?.is_file() {
            entries.push((name.to_string(), entry.path()));
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));

    for (name, from) in entries {
        if let Err(error) = std::fs::copy(&from, target.join(&name)) {
            let _ = std::fs::remove_dir_all(&target);
            return Err(io::Error::new(
                error.kind(),
                format!("备份 {} 失败：{error}", from.display()),
            ));
        }
    }
    Ok(target)
}

/// 只清理本模块生成的 `upgrade-v*` 快照，按目录名（含时间戳）排序保留最近若干份。
fn prune(dir: &Path) {
    let root = dir.join(BACKUP_DIR);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let mut snapshots: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("upgrade-v"))
        })
        .map(|entry| entry.path())
        .collect();
    if snapshots.len() <= MAX_SNAPSHOTS {
        return;
    }
    snapshots.sort();
    for stale in &snapshots[..snapshots.len() - MAX_SNAPSHOTS] {
        if let Err(error) = std::fs::remove_dir_all(stale) {
            log::warn!("清理旧升级快照失败（{}）：{error}", stale.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let mut suffix = [0u8; 8];
        getrandom::fill(&mut suffix).unwrap();
        std::env::temp_dir().join(format!(
            "ruterm-backup-test-{tag}-{}",
            suffix
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ))
    }

    #[test]
    fn auto_backup_snapshots_before_writes_and_prunes() {
        let dir = temp_dir("basic");
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("ruterm.db"), b"DB-CONTENT").unwrap();
        std::fs::write(dir.join("ruterm.db-wal"), b"WAL-CONTENT").unwrap();
        std::fs::write(dir.join("settings.json"), b"{}").unwrap();
        std::fs::write(dir.join("logs/session.log"), b"NOISY").unwrap();
        let mode = StorageMode::Global(dir.clone());

        auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        let root = dir.join(BACKUP_DIR);
        let first: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(first.len(), 1);
        assert_eq!(
            std::fs::read(first[0].join("ruterm.db")).unwrap(),
            b"DB-CONTENT"
        );
        assert_eq!(
            std::fs::read(first[0].join("ruterm.db-wal")).unwrap(),
            b"WAL-CONTENT"
        );
        assert_eq!(
            std::fs::read(first[0].join("settings.json")).unwrap(),
            b"{}"
        );
        assert!(!first[0].join("logs").exists());
        assert!(
            std::fs::read_to_string(dir.join(VERSION_MARKER))
                .unwrap()
                .starts_with("0.2.3\n")
        );

        // 同版本且数据未变：不重复备份。
        auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);

        // 同版本但数据变了（如降级使用过）：仍会滚动备份，不漏新数据。
        std::fs::write(dir.join("ruterm.db"), b"DOWNGRADED-DATA").unwrap();
        auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);

        // 版本变化继续滚动；超过上限时清理最旧的，绝不动用户目录其它文件。
        for version in ["0.3.0", "0.3.1", "0.3.2"] {
            std::fs::write(dir.join("ruterm.db"), format!("DATA-{version}").as_bytes()).unwrap();
            auto_backup_before_upgrade(&mode, version).unwrap();
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), MAX_SNAPSHOTS);
        assert!(
            std::fs::read_to_string(dir.join(VERSION_MARKER))
                .unwrap()
                .starts_with("0.3.2\n")
        );
        assert_eq!(
            std::fs::read(dir.join("ruterm.db")).unwrap(),
            b"DATA-0.3.2",
            "自动备份不得修改原数据"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
