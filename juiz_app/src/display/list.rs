//! 一覧 (`juiz process list` など) の絞り込みと表示 (issue #151・#170)
//!
//! `--namespace` で絞り込み、`--long` でネームスペースの列と行の下の詳細 (Composite の式の木など) を出す。

use juiz_core::anyhow;
use juiz_core::prelude::*;
use juiz_sdk::identifier::is_in_namespace;
use juiz_sdk::identifier::ProcessIdentifier;

use crate::namespace::checked_namespace;

/// 一覧の 1 行
pub(crate) struct ListEntry {
    pub namespace: String,
    pub name: String,
    pub type_name: String,
    pub identifier: String,
}

impl From<&ProcessIdentifier> for ListEntry {
    fn from(id: &ProcessIdentifier) -> Self {
        ListEntry {
            namespace: id.namespace.clone(),
            name: id.name.clone(),
            type_name: id.type_name.clone(),
            identifier: id.to_string(),
        }
    }
}

impl From<&ContainerIdentifier> for ListEntry {
    fn from(id: &ContainerIdentifier) -> Self {
        ListEntry {
            namespace: id.namespace.clone(),
            name: id.name.clone(),
            type_name: id.type_name.clone(),
            identifier: id.to_string(),
        }
    }
}

impl TryFrom<&str> for ListEntry {
    type Error = anyhow::Error;

    fn try_from(id: &str) -> JuizResult<Self> {
        let s: IdentifierStruct = id.to_owned().try_into()?;
        Ok(ListEntry {
            namespace: s.namespace,
            name: s.object_name,
            type_name: s.type_name,
            identifier: id.to_owned(),
        })
    }
}

/// 一覧の行の下に何も出さない (`list_rows` の `details`)
pub(crate) fn no_details(_: &ListEntry) -> Vec<String> {
    Vec::new()
}

/// 一覧の 1 行と、`--long` で行の下に出す詳細
pub(crate) struct ListRow {
    pub entry: ListEntry,
    pub details: Vec<String>,
}

/// 一覧を `namespace` で絞り込む (結果を返す関数)。
///
/// `long` のときは、絞り込んだ後の各行について `details` を呼び、詳細の行を添える
/// (Composite の式の木など、issue #170)。`long` でなければ呼ばない。
pub(crate) fn list_rows(
    entries: Vec<ListEntry>,
    namespace: Option<&str>,
    long: bool,
    details: &dyn Fn(&ListEntry) -> Vec<String>,
) -> JuizResult<Vec<ListRow>> {
    let filter = match namespace {
        Some(ns) => checked_namespace(ns)?,
        None => String::new(),
    };
    Ok(entries
        .into_iter()
        .filter(|e| is_in_namespace(&e.namespace, &filter))
        .map(|entry| ListRow {
            details: if long { details(&entry) } else { Vec::new() },
            entry,
        })
        .collect())
}

/// 一覧を文字列にする (表示する関数、最後の改行は付けない)。
///
/// 既定は今までどおり ID の配列 (`["core://core/process/robot1/inc0::increment", ...]`)。
/// `long` なら `NAMESPACE NAME TYPE ID` の表にし(ルートのネームスペースは `/`)、詳細を字下げして行の下に出す。
pub(crate) fn format_list(rows: &[ListRow], long: bool) -> String {
    if !long {
        let ids: Vec<&String> = rows.iter().map(|r| &r.entry.identifier).collect();
        return format!("{ids:?}");
    }
    let cells: Vec<[String; 4]> = rows
        .iter()
        .map(|r| {
            let e = &r.entry;
            [
                format!("/{}", e.namespace),
                e.name.clone(),
                e.type_name.clone(),
                e.identifier.clone(),
            ]
        })
        .collect();
    let header = [
        "NAMESPACE".to_owned(),
        "NAME".to_owned(),
        "TYPE".to_owned(),
        "ID".to_owned(),
    ];
    let mut widths = header.clone().map(|h| h.len());
    for row in cells.iter() {
        for (w, c) in widths.iter_mut().zip(row.iter()) {
            *w = (*w).max(c.chars().count());
        }
    }
    let format_row = |row: &[String; 4]| {
        let line = format!(
            "{:w0$}  {:w1$}  {:w2$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2]
        );
        line.trim_end().to_owned()
    };
    let mut lines = vec![format_row(&header)];
    for (r, row) in rows.iter().zip(cells.iter()) {
        lines.push(format_row(row));
        lines.extend(r.details.iter().map(|d| format!("    {d}")));
    }
    lines.join("\n")
}

/// [`list_rows`] で絞り込んで [`format_list`] で文字列にする (テストの道具)
#[cfg(test)]
fn list_text(
    entries: Vec<ListEntry>,
    namespace: Option<&str>,
    long: bool,
    details: &dyn Fn(&ListEntry) -> Vec<String>,
) -> JuizResult<String> {
    Ok(format_list(&list_rows(entries, namespace, long, details)?, long))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> ListEntry {
        id.try_into().unwrap()
    }

    fn entries() -> Vec<ListEntry> {
        vec![
            entry("core://core/process/inc0::increment"),
            entry("core://core/process/robot1/inc0::increment"),
            entry("core://core/process/robot1/arm/inc1::increment"),
            entry("http://127.0.0.1:8000/process/robot10/inc0::increment"),
        ]
    }

    #[test]
    fn entry_from_identifier_string() {
        let e = entry("http://127.0.0.1:8000/process/robot1/arm/inc1::increment");
        assert_eq!(e.namespace, "robot1/arm");
        assert_eq!(e.name, "inc1");
        assert_eq!(e.type_name, "increment");
    }

    #[test]
    fn format_list_filters_by_namespace() {
        assert_eq!(
            list_text(entries(), Some("robot1"), false, &no_details).unwrap(),
            r#"["core://core/process/robot1/inc0::increment", "core://core/process/robot1/arm/inc1::increment"]"#
        );
        assert_eq!(
            list_text(entries(), Some("/robot1/arm"), false, &no_details).unwrap(),
            r#"["core://core/process/robot1/arm/inc1::increment"]"#
        );
        // 指定なし・`/` は絞らない
        assert_eq!(
            list_text(entries(), None, false, &no_details).unwrap(),
            list_text(entries(), Some("/"), false, &no_details).unwrap()
        );
        assert!(list_text(entries(), Some("a:b"), false, &no_details).is_err());
    }

    #[test]
    fn format_list_long_shows_namespace_column() {
        let s = list_text(entries(), Some("robot1"), true, &no_details).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 3, "{s}");
        assert!(lines[0].starts_with("NAMESPACE"), "{s}");
        assert!(lines[1].starts_with("/robot1 "), "{s}");
        assert!(lines[1].contains(" inc0 "), "{s}");
        assert!(lines[2].starts_with("/robot1/arm "), "{s}");
        assert!(
            lines[2].ends_with("core://core/process/robot1/arm/inc1::increment"),
            "{s}"
        );
        let root = list_text(entries(), None, true, &no_details).unwrap();
        assert!(root.lines().nth(1).unwrap().starts_with("/ "), "{root}");
    }

    #[test]
    fn format_list_long_shows_details_under_row() {
        let details = |e: &ListEntry| {
            if e.name == "inc1" {
                vec!["increment".to_owned(), "└─ arg1 = $x".to_owned()]
            } else {
                Vec::new()
            }
        };
        let s = list_text(entries(), Some("robot1"), true, &details).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 5, "{s}");
        assert!(lines[2].starts_with("/robot1/arm "), "{s}");
        assert_eq!(lines[3], "    increment");
        assert_eq!(lines[4], "    └─ arg1 = $x");
        // long でなければ呼ばない
        let s = list_text(entries(), Some("robot1"), false, &|_| panic!("called")).unwrap();
        assert!(s.starts_with('['), "{s}");
    }
}
