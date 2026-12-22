//! 命令片段库：名称 + 单行命令 + 可选备注，存加密库 `settings.snippets`。
//!
//! 数据只描述"发什么"；插入还是执行由界面决定（执行在末尾补一个回车）。
//! 校验文案拿不到 `cx`，统一给中文原文，界面展示前再经词条表翻译。

use serde::{Deserialize, Serialize};

/// 片段条数上限：列表可搜索，超出多半是误导入。
pub const MAX_SNIPPETS: usize = 500;
/// 名称长度上限（按字符计）。
pub const MAX_NAME_CHARS: usize = 80;
/// 单条命令上限：一条片段不该长时间占住终端输入通道。
pub const MAX_COMMAND_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSnippet {
    /// 展示名，搜索也匹配它。
    pub name: String,
    /// 原样写给终端的命令（单行）。
    pub command: String,
    /// 备注，仅用于检索与辨认，不发送。
    #[serde(default)]
    pub note: String,
}

impl CommandSnippet {
    /// 名称是否可用；留空时界面显示「未命名片段」，不把界面语言写进数据。
    pub fn has_name(&self) -> bool {
        !self.name.trim().is_empty()
    }
}

/// 校验并规范化表单输入。
pub fn validate(name: &str, command: &str, note: &str) -> Result<CommandSnippet, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("片段名称不能为空");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err("片段名称过长（最多 80 个字符）");
    }
    if command.trim().is_empty() {
        return Err("命令内容不能为空");
    }
    if command.contains(['\r', '\n']) {
        return Err("命令片段仅支持单行命令");
    }
    if command.contains('\0') {
        return Err("命令内容包含无法发送的字符");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err("命令内容过长（最多 16 KB）");
    }
    Ok(CommandSnippet {
        name: name.to_string(),
        command: command.to_string(),
        note: note.trim().to_string(),
    })
}

/// 解析存储的 JSON；损坏或含坏条目时只保留可用片段。
pub fn from_json(text: &str) -> Vec<CommandSnippet> {
    let Ok(list) = serde_json::from_str::<Vec<CommandSnippet>>(text) else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|snippet| {
            snippet.has_name()
                && !snippet.command.trim().is_empty()
                && !snippet.command.contains(['\r', '\n', '\0'])
                // ESC 等其余控制字符一并拒收：虽然无法执行第二条命令（\r 已滤），
                // 但能伪造终端显示内容（假提示符、假输出）。行内 Tab 照旧放行。
                && !snippet.command.chars().any(|c| c.is_control() && c != '\t')
                && snippet.command.len() <= MAX_COMMAND_BYTES
        })
        .take(MAX_SNIPPETS)
        .collect()
}

pub fn to_json(snippets: &[CommandSnippet]) -> String {
    serde_json::to_string(snippets).unwrap_or_else(|_| "[]".to_string())
}

/// 提取命令模板里的 `<...>` 占位符名（不含尖括号），按出现顺序去重。
///
/// 只认尖括号内不含空白与 shell 元字符的片段，避免把 `2>/dev/null`、
/// `< file` 这类重定向误当成占位符。用于「执行 / 插入命令前先填参数」。
pub fn placeholders(command: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = command;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            // 没有闭合的 `>`：后面全是普通文本（可能是输入重定向）。
            break;
        };
        let name = &after[..end];
        if !name.is_empty()
            && !name.contains(char::is_whitespace)
            && !name.contains([
                '<', '>', '/', '\\', '|', ';', '&', '$', '*', '?', '(', ')', '\'', '"',
            ])
            && !names.iter().any(|existing| existing == name)
        {
            names.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    names
}

/// 用 `values` 里的值替换命令中的 `<占位符>`；键是不含尖括号的名字。
///
/// 单次扫描替换：即使填入的值本身含 `<...>` 也不会被再次当成占位符。
pub fn fill_placeholders(command: &str, values: &[(String, String)]) -> String {
    let mut out = String::with_capacity(command.len());
    let mut rest = command;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push('<');
            out.push_str(after);
            return out;
        };
        let name = &after[..end];
        match values.iter().find(|(key, _)| key == name) {
            Some((_, value)) => out.push_str(value),
            None => {
                out.push('<');
                out.push_str(name);
                out.push('>');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// 导入合并的统计：新增、重复跳过、超出条数上限。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub duplicates: usize,
    pub over_limit: usize,
}

/// 去重键：名称与命令都去掉首尾空白后比较；备注不参与。
fn import_key(snippet: &CommandSnippet) -> (String, String) {
    (
        snippet.name.trim().to_string(),
        snippet.command.trim().to_string(),
    )
}

/// 把导入的片段合并进现有列表：同名且同命令视为重复，不覆盖现有条目。
pub fn merge_imported(
    existing: &[CommandSnippet],
    imported: &[CommandSnippet],
) -> (Vec<CommandSnippet>, ImportSummary) {
    let mut merged = existing.to_vec();
    let mut seen: std::collections::HashSet<(String, String)> =
        existing.iter().map(import_key).collect();
    let mut summary = ImportSummary::default();
    for snippet in imported {
        let key = import_key(snippet);
        if seen.contains(&key) {
            summary.duplicates += 1;
            continue;
        }
        if merged.len() >= MAX_SNIPPETS {
            summary.over_limit += 1;
            continue;
        }
        seen.insert(key);
        merged.push(snippet.clone());
        summary.added += 1;
    }
    (merged, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_trims_labels_and_keeps_command() {
        let snippet =
            validate("  重启 nginx  ", " sudo systemctl restart nginx ", " 运维 ").unwrap();
        assert_eq!(snippet.name, "重启 nginx");
        assert_eq!(snippet.command, " sudo systemctl restart nginx ");
        assert_eq!(snippet.note, "运维");
    }

    #[test]
    fn validate_rejects_blank_multiline_and_oversized_inputs() {
        assert_eq!(validate(" ", "ls", "").unwrap_err(), "片段名称不能为空");
        assert_eq!(validate("x", "  ", "").unwrap_err(), "命令内容不能为空");
        assert_eq!(
            validate("x", "a\nb", "").unwrap_err(),
            "命令片段仅支持单行命令"
        );
        assert_eq!(
            validate("x", "a\rb", "").unwrap_err(),
            "命令片段仅支持单行命令"
        );
        assert_eq!(
            validate("x", "a\0b", "").unwrap_err(),
            "命令内容包含无法发送的字符"
        );
        assert_eq!(
            validate(&"x".repeat(MAX_NAME_CHARS + 1), "ls", "").unwrap_err(),
            "片段名称过长（最多 80 个字符）"
        );
        assert_eq!(
            validate("x", &"a".repeat(MAX_COMMAND_BYTES + 1), "").unwrap_err(),
            "命令内容过长（最多 16 KB）"
        );
    }

    #[test]
    fn json_roundtrip_drops_bad_entries() {
        let good = CommandSnippet {
            name: "看磁盘".into(),
            command: "df -h".into(),
            note: "容量".into(),
        };
        let list = vec![
            good.clone(),
            CommandSnippet {
                name: " ".into(),
                command: "rm -rf /".into(),
                note: "".into(),
            },
            CommandSnippet {
                name: "多行".into(),
                command: "echo a\necho b".into(),
                note: "".into(),
            },
        ];
        assert_eq!(from_json(&to_json(&list)), vec![good]);
        assert!(from_json("not json").is_empty());
        assert!(from_json("").is_empty());
    }

    #[test]
    fn from_json_caps_entry_count() {
        let list: Vec<_> = (0..MAX_SNIPPETS + 5)
            .map(|index| CommandSnippet {
                name: format!("s{index}"),
                command: "true".into(),
                note: String::new(),
            })
            .collect();
        assert_eq!(from_json(&to_json(&list)).len(), MAX_SNIPPETS);
    }

    #[test]
    fn import_merges_and_dedupes_by_name_and_command() {
        let snippet = |name: &str, command: &str, note: &str| CommandSnippet {
            name: name.into(),
            command: command.into(),
            note: note.into(),
        };
        let existing = vec![snippet("看磁盘", "df -h", "容量")];
        let imported = vec![
            // 首尾空白不影响去重。
            snippet(" 看磁盘 ", "df -h ", "另一条备注"),
            // 名称相同但命令不同，保留。
            snippet("看磁盘", "du -sh .", ""),
            // 文件内部重复只收一条。
            snippet("看进程", "ps aux", ""),
            snippet("看进程", "ps aux", "重复"),
        ];
        let (merged, summary) = merge_imported(&existing, &imported);
        assert_eq!(
            summary,
            ImportSummary {
                added: 2,
                duplicates: 2,
                over_limit: 0,
            }
        );
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].note, "容量", "已有条目不能被导入覆盖");
        assert_eq!(merged[1].command, "du -sh .");
        assert_eq!(merged[2].name, "看进程");
    }

    #[test]
    fn placeholders_extracts_unique_names_in_order() {
        assert_eq!(placeholders("groups <用户名>"), vec!["用户名"]);
        assert_eq!(
            placeholders("ssh-copy-id <用户>@<主机>"),
            vec!["用户", "主机"]
        );
        // 同一占位符出现两次只收一个输入框。
        assert_eq!(placeholders("robocopy <目录> <目录> /E"), vec!["目录"]);
        assert!(placeholders("df -h").is_empty());
    }

    #[test]
    fn placeholders_ignores_shell_redirections() {
        assert!(placeholders("du -sh * 2>/dev/null | sort -hr").is_empty());
        assert!(placeholders("grep x < input.txt > output.txt").is_empty());
        assert!(placeholders("cat <<EOF").is_empty());
        assert!(placeholders("echo <未闭合").is_empty());
    }

    #[test]
    fn fill_placeholders_replaces_all_occurrences() {
        let values = vec![
            ("用户".to_string(), "deploy".to_string()),
            ("主机".to_string(), "10.0.0.1".to_string()),
        ];
        assert_eq!(
            fill_placeholders("ssh-copy-id <用户>@<主机>", &values),
            "ssh-copy-id deploy@10.0.0.1"
        );
        // 值里含尖括号时不再被当成占位符二次替换。
        let nested = vec![("用户".to_string(), "<主机>".to_string())];
        assert_eq!(fill_placeholders("echo <用户>", &nested), "echo <主机>");
        // 没有对应值的占位符原样保留。
        assert_eq!(fill_placeholders("echo <未知>", &values), "echo <未知>");
    }

    #[test]
    fn import_stops_at_snippet_limit() {
        let existing: Vec<_> = (0..MAX_SNIPPETS - 1)
            .map(|index| CommandSnippet {
                name: format!("s{index}"),
                command: format!("true {index}"),
                note: String::new(),
            })
            .collect();
        let imported = vec![
            CommandSnippet {
                name: "新片段".into(),
                command: "echo ok".into(),
                note: String::new(),
            },
            CommandSnippet {
                name: "再来一条".into(),
                command: "echo no".into(),
                note: String::new(),
            },
        ];
        let (merged, summary) = merge_imported(&existing, &imported);
        assert_eq!(merged.len(), MAX_SNIPPETS);
        assert_eq!(summary.added, 1);
        assert_eq!(summary.over_limit, 1);
    }
}
