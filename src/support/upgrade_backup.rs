//! 启动前自动数据快照：不依赖用户手工备份。
//!
//! 用户不会在升级前手动备份（也不该要求他们会），所以程序在**任何开库与迁移写入
//! 之前**自动备份整个数据目录的顶层文件，分两层：
//!
//! - **升级前基线** `backups/pre-upgrade-v<版本>/`：首次升级到某版本时创建一次，
//!   永不自动清理，确保用户升级后哪怕用了很久，也始终有一份原始现场可回退；
//! - **滚动快照** `backups/upgrade-v<版本>-<秒>/`：版本号或数据目录指纹（文件名 /
//!   大小 / 修改时间）变化时刷新，最多保留最近 3 份，覆盖「升级 → 降级使用 →
//!   再升级」这类版本标记相同但数据已变化的场景。
//!
//! 只有完整复制成功才写状态标记；失败只记日志并保留旧标记，下次启动自动重试。
//! 快照是纯读操作：不打开、不修改任何数据库文件；连同 `ruterm.db-wal` / `-shm`
//! 一起复制，恢复时整目录覆盖即可回到快照时的状态。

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
/// 已创建的永久升级前基线版本标记（非敏感）。
const BASELINE_MARKER: &str = "backup-baseline.txt";
/// 永久基线目录前缀（不参与滚动清理）。
const BASELINE_PREFIX: &str = "pre-upgrade-v";
/// 最多保留几份滚动快照。
const MAX_SNAPSHOTS: usize = 3;

/// 版本或数据目录变化时，在任何开库 / 迁移写入前自动快照；无变化直接返回。
pub(crate) fn auto_backup_before_upgrade(mode: &StorageMode, version: &str) -> io::Result<()> {
    let dir = mode.dir();
    // 首次升级到该版本时留一份永不自动清理的原始现场：滚动快照只保留最近 3 份，
    // 若没有基线，用户升级后正常使用几天就可能找不到升级前的备份而无法回退。
    let baseline = ensure_baseline(dir, version);
    let rolling = match baseline {
        // 刚创建的基线内容就是本次启动前的现场，直接复用为本次滚动快照，不重复复制。
        Ok(true) => mark_rolling(dir, version),
        Ok(false) => rolling_snapshot(dir, version),
        // 基线失败时仍尽量做滚动快照；下面再把基线错误报给状态栏，下次启动重试。
        Err(_) => rolling_snapshot(dir, version),
    };
    baseline.map(|_| ())?;
    rolling
}

/// 首次遇到某版本时创建 `backups/pre-upgrade-v<版本>/`，返回是否本次新建；已存在则不覆盖。
fn ensure_baseline(dir: &Path, version: &str) -> io::Result<bool> {
    let marker = dir.join(BASELINE_MARKER);
    if std::fs::read_to_string(&marker)
        .ok()
        .is_some_and(|text| text.trim() == version)
    {
        return Ok(false);
    }
    let target = dir
        .join(BACKUP_DIR)
        .join(format!("{BASELINE_PREFIX}{version}"));
    if !target.exists() {
        copy_snapshot(dir, &target)?;
    }
    std::fs::write(&marker, version)?;
    Ok(true)
}

/// 版本或数据指纹变化时的滚动快照；无变化直接返回。
fn rolling_snapshot(dir: &Path, version: &str) -> io::Result<()> {
    let stamp = format!("{version}\n{}", fingerprint(dir)?);
    if std::fs::read_to_string(dir.join(VERSION_MARKER))
        .ok()
        .is_some_and(|text| text.trim() == stamp)
    {
        return Ok(());
    }
    snapshot(dir, version)?;
    mark_rolling(dir, version)
}

/// 只有完整备份成功才写滚动标记；失败时下次启动继续尝试。
fn mark_rolling(dir: &Path, version: &str) -> io::Result<()> {
    let stamp = format!("{version}\n{}", fingerprint(dir)?);
    std::fs::write(dir.join(VERSION_MARKER), stamp)?;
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
        if is_managed_entry(&name) {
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

/// 快照目录自身、状态标记与会话日志都不是用户数据，不参与备份与指纹。
fn is_managed_entry(name: &str) -> bool {
    name == BACKUP_DIR || name == VERSION_MARKER || name == BASELINE_MARKER || name == "logs"
}

/// 生成一份带唯一名字的滚动快照目录。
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
    copy_snapshot(dir, &target)?;
    Ok(target)
}

/// 把 `dir` 下所有顶层文件（含数据库 WAL/SHM 与旧版文件）复制到 `target`。
/// 中途失败时清掉半成品，绝不留下「看似成功」的残缺备份。
fn copy_snapshot(dir: &Path, target: &Path) -> io::Result<()> {
    // 基线是首次创建的，`backups/` 可能还不存在；先建好父目录再复制。
    std::fs::create_dir_all(target)?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_managed_entry(name) {
            continue;
        }
        if entry.file_type()?.is_file() {
            entries.push((name.to_string(), entry.path()));
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));

    for (name, from) in entries {
        if let Err(error) = std::fs::copy(&from, target.join(&name)) {
            let _ = std::fs::remove_dir_all(target);
            return Err(io::Error::new(
                error.kind(),
                format!("备份 {} 失败：{error}", from.display()),
            ));
        }
    }
    Ok(())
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
        let baseline = root.join("pre-upgrade-v0.2.3");
        assert!(baseline.is_dir(), "首次升级必须留下永久基线");
        assert_eq!(
            std::fs::read(baseline.join("ruterm.db")).unwrap(),
            b"DB-CONTENT"
        );
        assert_eq!(
            std::fs::read(baseline.join("ruterm.db-wal")).unwrap(),
            b"WAL-CONTENT"
        );
        assert_eq!(
            std::fs::read(baseline.join("settings.json")).unwrap(),
            b"{}"
        );
        assert!(!baseline.join("logs").exists());
        assert!(!baseline.join(BASELINE_MARKER).exists());
        assert!(!baseline.join(VERSION_MARKER).exists());
        assert_eq!(
            std::fs::read_to_string(dir.join(BASELINE_MARKER)).unwrap(),
            "0.2.3"
        );
        // 首次只生成永久基线，并复用为当次滚动快照，不重复复制同一份数据。
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert!(
            std::fs::read_to_string(dir.join(VERSION_MARKER))
                .unwrap()
                .starts_with("0.2.3\n")
        );

        // 同版本且数据未变：不重复备份。
        auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);

        // 同版本但数据变了（如降级使用过）：新增滚动快照，基线保持升级前原始现场。
        std::fs::write(dir.join("ruterm.db"), b"DOWNGRADED-DATA").unwrap();
        auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        assert_eq!(
            std::fs::read(baseline.join("ruterm.db")).unwrap(),
            b"DB-CONTENT",
            "基线不得被后续数据覆盖"
        );

        // 多次数据变化产生滚动快照；超过上限时只清理 upgrade-v*，永久基线始终保留。
        for i in 0..5 {
            std::fs::write(
                dir.join("ruterm.db"),
                format!("DATA-{}-{}", i, "x".repeat(i)).as_bytes(),
            )
            .unwrap();
            auto_backup_before_upgrade(&mode, "0.2.3").unwrap();
        }
        assert_eq!(rolling_count(&root), MAX_SNAPSHOTS);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), MAX_SNAPSHOTS + 1);

        // 版本变化：另建该版本的基线，不覆盖旧版本基线。
        for version in ["0.3.0", "0.3.1", "0.3.2"] {
            std::fs::write(dir.join("ruterm.db"), format!("DATA-{version}").as_bytes()).unwrap();
            auto_backup_before_upgrade(&mode, version).unwrap();
            assert!(root.join(format!("pre-upgrade-v{version}")).is_dir());
        }
        assert!(
            std::fs::read_to_string(dir.join(VERSION_MARKER))
                .unwrap()
                .starts_with("0.3.2\n")
        );
        assert_eq!(
            std::fs::read(baseline.join("ruterm.db")).unwrap(),
            b"DB-CONTENT",
            "多次滚动与版本升级后，升级前基线仍完好，回退始终可用"
        );
        assert_eq!(
            std::fs::read(dir.join("ruterm.db")).unwrap(),
            b"DATA-0.3.2",
            "自动备份不得修改原数据"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rolling_count(root: &Path) -> usize {
        std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("upgrade-v"))
            })
            .count()
    }
}
