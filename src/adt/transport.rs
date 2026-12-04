use crate::adt::atc::{encode_uri_component, AtcTarget};
use crate::adt::read::{get_inactive_objects, run_sql_query};
use crate::error::{AppError, Result};
use crate::transport::AdtTransport;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

fn valid_user_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^[A-Z0-9_.-]{1,12}$").unwrap())
}

fn valid_tr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^[A-Z0-9]{4,20}$").unwrap())
}

fn tr_function_label(code: &str) -> &'static str {
    match code.trim().to_ascii_uppercase().as_str() {
        "K" => "Workbench Request",
        "W" => "Customizing Request",
        "T" => "Transport of Copies",
        "S" => "Development/Correction Task",
        "Q" => "Customizing Task",
        "R" => "Repair",
        "X" => "Unclassified Task",
        _ => "",
    }
}

fn tr_status_label(code: &str) -> &'static str {
    match code.trim().to_ascii_uppercase().as_str() {
        "D" => "Modifiable",
        "L" => "Modifiable (Protected)",
        "O" => "Release Started",
        "R" => "Released",
        "N" => "Released (Import Protection)",
        _ => "",
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportSummary {
    pub number: String,
    pub function_code: String,
    pub status_code: String,
    pub target: String,
    pub owner: String,
    pub date: String,
    pub time: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TransportListResult {
    pub user: String,
    pub status: String,
    pub category: String,
    pub count: usize,
    pub transports: Vec<TransportSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportHeader {
    pub number: String,
    pub function_code: String,
    pub status_code: String,
    pub target: String,
    pub owner: String,
    pub date: String,
    pub time: String,
    pub parent_number: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportTask {
    pub number: String,
    pub function_code: String,
    pub status_code: String,
    pub owner: String,
    pub date: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportObject {
    pub trkorr: String,
    pub pgmid: String,
    pub object: String,
    pub name: String,
    pub locked: bool,
    pub lock_flag: String,
    pub inactive: bool,
    pub atc_checkable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedObject {
    pub pgmid: String,
    pub object: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TransportDetail {
    pub header: TransportHeader,
    pub tasks: Vec<TransportTask>,
    pub objects: Vec<TransportObject>,
    pub inactive_in_transport: Vec<String>,
    pub atc_targets: Vec<AtcTarget>,
    pub skipped_objects: Vec<SkippedObject>,
}

/// Validate SAP username (`^[A-Z0-9_.-]{1,12}$` or `*`).
pub fn validate_user(default_user: &str, user: Option<&str>) -> Result<String> {
    let raw = user
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_user.trim());
    let clean = raw.to_ascii_uppercase();
    if clean != "*" && !valid_user_re().is_match(&clean) {
        return Err(AppError::Validation(format!(
            "Invalid SAP user \"{clean}\"."
        )));
    }
    Ok(clean)
}

/// Validate SAP transport request or task number (`^[A-Z0-9]{4,20}$`).
pub fn validate_transport_number(transport_number: &str) -> Result<String> {
    let tr = transport_number.trim().to_ascii_uppercase();
    if !valid_tr_re().is_match(&tr) {
        return Err(AppError::Validation(format!(
            "Invalid transport_number \"{transport_number}\"."
        )));
    }
    Ok(tr)
}

/// Validate transport status filter (`D`, `R`, `ALL`).
pub fn validate_status(status: &str) -> Result<String> {
    let trimmed = status.trim();
    let clean = if trimmed.is_empty() {
        "D".to_string()
    } else {
        trimmed.to_ascii_uppercase()
    };
    match clean.as_str() {
        "D" | "R" | "ALL" => Ok(clean),
        _ => Err(AppError::Validation(format!(
            "Invalid status \"{status}\". Allowed: D, R, ALL."
        ))),
    }
}

/// Validate transport category filter (`K`, `W`, `ALL`).
pub fn validate_category(category: &str) -> Result<String> {
    let trimmed = category.trim();
    let clean = if trimmed.is_empty() {
        "ALL".to_string()
    } else {
        trimmed.to_ascii_uppercase()
    };
    match clean.as_str() {
        "K" | "W" | "ALL" => Ok(clean),
        _ => Err(AppError::Validation(format!(
            "Invalid category \"{category}\". Allowed: K, W, ALL."
        ))),
    }
}

/// Map an E071 object entry to an ADT URI suitable for ATC runs, or `None` if non-code.
pub fn map_e071_to_atc_target(pgmid: &str, object: &str, obj_name: &str) -> Option<AtcTarget> {
    let pgmid_clean = pgmid.trim().to_ascii_uppercase();
    let obj_clean = object.trim().to_ascii_uppercase();
    let raw_name = obj_name.trim();
    if raw_name.is_empty() {
        return None;
    }

    let first_token = raw_name.split_whitespace().next()?.to_ascii_uppercase();
    let enc = encode_uri_component(&first_token.to_ascii_lowercase());

    match pgmid_clean.as_str() {
        "R3TR" => {
            let (uri_prefix, adt_type) = match obj_clean.as_str() {
                "PROG" => ("/sap/bc/adt/programs/programs/", "PROG/P"),
                "CLAS" => ("/sap/bc/adt/oo/classes/", "CLAS/OC"),
                "INTF" => ("/sap/bc/adt/oo/interfaces/", "INTF/OI"),
                "FUGR" => ("/sap/bc/adt/functions/groups/", "FUGR/F"),
                "DDLS" => ("/sap/bc/adt/ddic/ddl/sources/", "DDLS/DF"),
                "BDEF" => ("/sap/bc/adt/bo/behaviordefinitions/", "BDEF/BDO"),
                _ => return None,
            };
            Some(AtcTarget {
                uri: format!("{uri_prefix}{enc}"),
                name: first_token,
                object_type: adt_type.to_string(),
                package_name: String::new(),
                description: String::new(),
            })
        }
        "LIMU" => match obj_clean.as_str() {
            "METH" | "CPUB" | "CPRI" | "CPRO" | "CLSD" | "CINC" => Some(AtcTarget {
                uri: format!("/sap/bc/adt/oo/classes/{enc}"),
                name: first_token,
                object_type: "CLAS/OC".to_string(),
                package_name: String::new(),
                description: String::new(),
            }),
            "REPS" => Some(AtcTarget {
                uri: format!("/sap/bc/adt/programs/programs/{enc}"),
                name: first_token,
                object_type: "PROG/P".to_string(),
                package_name: String::new(),
                description: String::new(),
            }),
            _ => None,
        },
        _ => None,
    }
}

fn col(row: &HashMap<String, String>, name: &str) -> String {
    row.get(name).cloned().unwrap_or_default()
}

/// List top-level transport requests from `E070` LEFT OUTER JOIN `E07T`.
pub async fn list_transports(
    t: &dyn AdtTransport,
    default_user: &str,
    user: Option<&str>,
    status: &str,
    category: &str,
    filter: &str,
    max_results: usize,
) -> Result<TransportListResult> {
    let clean_user = validate_user(default_user, user)?;
    let clean_status = validate_status(status)?;
    let clean_category = validate_category(category)?;

    let limit = if max_results == 0 {
        50
    } else {
        max_results.clamp(1, 200)
    };
    let fetch_rows = if !filter.trim().is_empty() {
        (limit * 3).clamp(100, 500)
    } else {
        limit
    };

    let mut where_clauses = vec!["a~STRKORR = ''".to_string()];
    if clean_user != "*" {
        where_clauses.push(format!("a~AS4USER = '{clean_user}'"));
    }
    if clean_status != "ALL" {
        where_clauses.push(format!("a~TRSTATUS = '{clean_status}'"));
    }
    if clean_category != "ALL" {
        where_clauses.push(format!("a~TRFUNCTION = '{clean_category}'"));
    }

    let sql = format!(
        "SELECT a~TRKORR, a~TRFUNCTION, a~TRSTATUS, a~TARSYSTEM, a~AS4USER, a~AS4DATE, a~AS4TIME, t~AS4TEXT \
         FROM E070 AS a LEFT OUTER JOIN E07T AS t ON t~TRKORR = a~TRKORR AND t~LANGU = 'E' \
         WHERE {} \
         ORDER BY a~AS4DATE DESCENDING, a~AS4TIME DESCENDING",
        where_clauses.join(" AND ")
    );

    let mut rows = run_sql_query(t, &sql, fetch_rows).await?;

    let filter_lower = filter.trim().to_ascii_lowercase();
    if !filter_lower.is_empty() {
        rows.retain(|r| {
            col(r, "TRKORR")
                .to_ascii_lowercase()
                .contains(&filter_lower)
                || col(r, "AS4TEXT")
                    .to_ascii_lowercase()
                    .contains(&filter_lower)
        });
    }
    rows.truncate(limit);

    let transports = rows
        .into_iter()
        .map(|r| TransportSummary {
            number: col(&r, "TRKORR"),
            function_code: col(&r, "TRFUNCTION"),
            status_code: col(&r, "TRSTATUS"),
            target: col(&r, "TARSYSTEM"),
            owner: col(&r, "AS4USER"),
            date: col(&r, "AS4DATE"),
            time: col(&r, "AS4TIME"),
            description: col(&r, "AS4TEXT"),
        })
        .collect::<Vec<_>>();

    Ok(TransportListResult {
        user: clean_user,
        status: clean_status,
        category: clean_category,
        count: transports.len(),
        transports,
    })
}

/// Retrieve details, tasks, objects, inactive flags, and ATC-checkable targets of a TR/Task.
pub async fn get_transport(
    t: &dyn AdtTransport,
    transport_number: &str,
    include_inactive_check: bool,
) -> Result<TransportDetail> {
    let tr = validate_transport_number(transport_number)?;

    let header_sql = format!(
        "SELECT a~TRKORR, a~TRFUNCTION, a~TRSTATUS, a~TARSYSTEM, a~AS4USER, a~AS4DATE, a~AS4TIME, a~STRKORR, t~AS4TEXT \
         FROM E070 AS a LEFT OUTER JOIN E07T AS t ON t~TRKORR = a~TRKORR AND t~LANGU = 'E' \
         WHERE a~TRKORR = '{tr}' OR a~STRKORR = '{tr}' \
         ORDER BY a~TRKORR"
    );

    let meta_rows = run_sql_query(t, &header_sql, 100).await?;
    let header_row = meta_rows
        .iter()
        .find(|r| col(r, "TRKORR") == tr)
        .ok_or_else(|| AppError::Validation(format!("Transport \"{tr}\" not found in E070.")))?;

    let task_rows: Vec<&HashMap<String, String>> = meta_rows
        .iter()
        .filter(|r| col(r, "STRKORR") == tr)
        .collect();

    let mut tr_numbers = vec![col(header_row, "TRKORR")];
    for task in &task_rows {
        tr_numbers.push(col(task, "TRKORR"));
    }
    let in_clause = tr_numbers
        .iter()
        .map(|n| format!("'{n}'"))
        .collect::<Vec<_>>()
        .join(", ");

    let obj_sql = format!(
        "SELECT TRKORR, PGMID, OBJECT, OBJ_NAME, LOCKFLAG \
         FROM E071 WHERE TRKORR IN ({in_clause}) \
         ORDER BY TRKORR, PGMID, OBJECT, OBJ_NAME"
    );
    let obj_rows = run_sql_query(t, &obj_sql, 1000).await?;

    let mut inactive_set = HashSet::new();
    if include_inactive_check {
        if let Ok(items) = get_inactive_objects(t).await {
            for item in items {
                let n = item.name.trim().to_ascii_uppercase();
                if !n.is_empty() {
                    inactive_set.insert(n);
                }
            }
        }
    }

    let mut atc_targets = Vec::new();
    let mut seen_target_uris = HashSet::new();
    let mut skipped_objects = Vec::new();
    let mut seen_skipped = HashSet::new();
    let mut objects = Vec::with_capacity(obj_rows.len());
    let mut inactive_in_transport = Vec::new();
    let mut seen_inactive = HashSet::new();

    for r in &obj_rows {
        let pgmid = col(r, "PGMID");
        let object = col(r, "OBJECT");
        let name_clean = col(r, "OBJ_NAME").trim().to_string();
        let lock_flag = col(r, "LOCKFLAG");
        let trkorr = col(r, "TRKORR");

        let upper_name = name_clean.to_ascii_uppercase();
        let first_token = name_clean
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();

        let is_inactive = include_inactive_check
            && (inactive_set.contains(&upper_name)
                || (!first_token.is_empty() && inactive_set.contains(&first_token)));

        let mapped = map_e071_to_atc_target(&pgmid, &object, &name_clean);
        let atc_checkable = mapped.is_some();

        if let Some(tgt) = mapped {
            if seen_target_uris.insert(tgt.uri.clone()) {
                atc_targets.push(tgt);
            }
        } else {
            let skip_key = format!("{pgmid}|{object}|{name_clean}");
            if seen_skipped.insert(skip_key) {
                skipped_objects.push(SkippedObject {
                    pgmid: pgmid.clone(),
                    object: object.clone(),
                    name: name_clean.clone(),
                });
            }
        }

        if is_inactive {
            let label = format!("{pgmid} {object} {name_clean}");
            if seen_inactive.insert(label.clone()) {
                inactive_in_transport.push(label);
            }
        }

        objects.push(TransportObject {
            trkorr,
            pgmid,
            object,
            name: name_clean,
            locked: !lock_flag.trim().is_empty(),
            lock_flag,
            inactive: is_inactive,
            atc_checkable,
        });
    }

    let header = TransportHeader {
        number: col(header_row, "TRKORR"),
        function_code: col(header_row, "TRFUNCTION"),
        status_code: col(header_row, "TRSTATUS"),
        target: col(header_row, "TARSYSTEM"),
        owner: col(header_row, "AS4USER"),
        date: col(header_row, "AS4DATE"),
        time: col(header_row, "AS4TIME"),
        parent_number: col(header_row, "STRKORR"),
        description: col(header_row, "AS4TEXT"),
    };

    let tasks = task_rows
        .into_iter()
        .map(|t_row| TransportTask {
            number: col(t_row, "TRKORR"),
            function_code: col(t_row, "TRFUNCTION"),
            status_code: col(t_row, "TRSTATUS"),
            owner: col(t_row, "AS4USER"),
            date: col(t_row, "AS4DATE"),
            description: col(t_row, "AS4TEXT"),
        })
        .collect();

    Ok(TransportDetail {
        header,
        tasks,
        objects,
        inactive_in_transport,
        atc_targets,
        skipped_objects,
    })
}

fn format_date(d: &str) -> String {
    let s = d.trim();
    if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8])
    } else if s.is_empty() {
        "-".to_string()
    } else {
        s.to_string()
    }
}

fn format_tr_status(code: &str) -> String {
    let c = code.trim().to_ascii_uppercase();
    let label = tr_status_label(&c);
    if !label.is_empty() {
        format!("{c} ({label})")
    } else if c.is_empty() {
        "-".to_string()
    } else {
        c
    }
}

fn format_tr_function(code: &str) -> String {
    let c = code.trim().to_ascii_uppercase();
    let label = tr_function_label(&c);
    if !label.is_empty() {
        format!("{c} ({label})")
    } else if c.is_empty() {
        "-".to_string()
    } else {
        c
    }
}

fn esc_md(s: &str) -> String {
    s.replace('|', "\\|")
        .replace("\r\n", " ")
        .replace('\n', " ")
}

/// Format transport list result as Markdown.
pub fn format_transport_list(res: &TransportListResult) -> String {
    let cat_str = if res.category == "ALL" {
        "ALL".to_string()
    } else {
        format_tr_function(&res.category)
    };
    let mut lines = vec![
        format!("## Transport Requests ({})", res.count),
        format!(
            "- **User:** `{}` · **Status:** {} · **Category:** {}",
            res.user,
            format_tr_status(&res.status),
            cat_str
        ),
        String::new(),
    ];

    if res.transports.is_empty() {
        lines.push("No transport requests matched the filter.".to_string());
        return lines.join("\n");
    }

    lines.push("| Transport | Type | Status | Target | Owner | Date | Description |".to_string());
    lines.push("|---|---|---|---|---|---|---|".to_string());
    for t in &res.transports {
        let target_disp = if t.target.is_empty() { "-" } else { &t.target };
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |",
            esc_md(&t.number),
            esc_md(&format_tr_function(&t.function_code)),
            esc_md(&format_tr_status(&t.status_code)),
            esc_md(target_disp),
            esc_md(&t.owner),
            format_date(&t.date),
            esc_md(&t.description),
        ));
    }
    lines.join("\n")
}

/// Format transport details, tasks, and objects as Markdown.
pub fn format_transport_detail(res: &TransportDetail) -> String {
    let h = &res.header;
    let desc = if h.description.is_empty() {
        "(none)"
    } else {
        &h.description
    };
    let owner = if h.owner.is_empty() { "-" } else { &h.owner };
    let target = if h.target.is_empty() { "-" } else { &h.target };

    let mut lines = vec![
        format!("## Transport: {}", h.number),
        format!("- **Description:** {desc}"),
        format!(
            "- **Type:** {} · **Status:** {}",
            format_tr_function(&h.function_code),
            format_tr_status(&h.status_code)
        ),
        format!(
            "- **Owner:** {owner} · **Target:** {target} · **Date:** {}",
            format_date(&h.date)
        ),
    ];

    if !h.parent_number.is_empty() {
        lines.push(format!("- **Parent Request:** `{}`", h.parent_number));
    }

    lines.push(format!(
        "- **Objects:** {} total ({} ATC-checkable ABAP code target(s), {} non-code/skipped)",
        res.objects.len(),
        res.atc_targets.len(),
        res.skipped_objects.len()
    ));

    if !res.inactive_in_transport.is_empty() {
        let joined = res
            .inactive_in_transport
            .iter()
            .map(|x| format!("`{x}`"))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "- **WARNING — Inactive Objects Detected ({}):** {joined}",
            res.inactive_in_transport.len()
        ));
    }

    if !res.tasks.is_empty() {
        lines.push(String::new());
        lines.push("### Tasks".to_string());
        lines.push("| Task | Type | Status | Owner | Description |".to_string());
        lines.push("|---|---|---|---|---|".to_string());
        for t in &res.tasks {
            lines.push(format!(
                "| `{}` | {} | {} | {} | {} |",
                esc_md(&t.number),
                esc_md(&format_tr_function(&t.function_code)),
                esc_md(&format_tr_status(&t.status_code)),
                esc_md(&t.owner),
                esc_md(&t.description),
            ));
        }
    }

    lines.push(String::new());
    lines.push("### Objects".to_string());
    if res.objects.is_empty() {
        lines.push("No objects in transport.".to_string());
        return lines.join("\n");
    }

    lines.push(
        "| TR / Task | PGMID | Type | Object Name | Lock | Active | ATC Target |".to_string(),
    );
    lines.push("|---|---|---|---|---|---|---|".to_string());
    for o in &res.objects {
        let lock_disp = if o.locked {
            if o.lock_flag.trim().is_empty() {
                "X"
            } else {
                o.lock_flag.trim()
            }
        } else {
            "-"
        };
        let active_disp = if o.inactive { "INACTIVE" } else { "Active" };
        let atc_disp = if o.atc_checkable { "Yes" } else { "-" };
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |",
            esc_md(&o.trkorr),
            esc_md(&o.pgmid),
            esc_md(&o.object),
            esc_md(&o.name),
            esc_md(lock_disp),
            active_disp,
            atc_disp,
        ));
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_r3tr_and_limu_entries_to_atc_targets() {
        let prog = map_e071_to_atc_target("R3TR", "PROG", "ZTEST_PROG").unwrap();
        assert_eq!(prog.uri, "/sap/bc/adt/programs/programs/ztest_prog");
        assert_eq!(prog.name, "ZTEST_PROG");
        assert_eq!(prog.object_type, "PROG/P");

        let clas = map_e071_to_atc_target("R3TR", "CLAS", "ZCL_MY_CLASS").unwrap();
        assert_eq!(clas.uri, "/sap/bc/adt/oo/classes/zcl_my_class");
        assert_eq!(clas.object_type, "CLAS/OC");

        let intf = map_e071_to_atc_target("R3TR", "INTF", "ZIF_MY_INTF").unwrap();
        assert_eq!(intf.uri, "/sap/bc/adt/oo/interfaces/zif_my_intf");
        assert_eq!(intf.object_type, "INTF/OI");

        let fugr = map_e071_to_atc_target("R3TR", "FUGR", "ZFG_TEST").unwrap();
        assert_eq!(fugr.uri, "/sap/bc/adt/functions/groups/zfg_test");
        assert_eq!(fugr.object_type, "FUGR/F");

        let ddls = map_e071_to_atc_target("R3TR", "DDLS", "ZI_CDS_VIEW").unwrap();
        assert_eq!(ddls.uri, "/sap/bc/adt/ddic/ddl/sources/zi_cds_view");
        assert_eq!(ddls.object_type, "DDLS/DF");

        let bdef = map_e071_to_atc_target("R3TR", "BDEF", "ZI_RAP_BO").unwrap();
        assert_eq!(bdef.uri, "/sap/bc/adt/bo/behaviordefinitions/zi_rap_bo");
        assert_eq!(bdef.object_type, "BDEF/BDO");

        // LIMU method entry with trailing method name
        let meth = map_e071_to_atc_target("LIMU", "METH", "ZCL_ORDER_PROC                EXECUTE")
            .unwrap();
        assert_eq!(meth.uri, "/sap/bc/adt/oo/classes/zcl_order_proc");
        assert_eq!(meth.name, "ZCL_ORDER_PROC");
        assert_eq!(meth.object_type, "CLAS/OC");

        for sub in ["CPUB", "CPRI", "CPRO", "CLSD", "CINC"] {
            let c = map_e071_to_atc_target("LIMU", sub, "zcl_demo").unwrap();
            assert_eq!(c.uri, "/sap/bc/adt/oo/classes/zcl_demo");
            assert_eq!(c.object_type, "CLAS/OC");
        }

        let reps = map_e071_to_atc_target("LIMU", "REPS", "ZINC_SUB").unwrap();
        assert_eq!(reps.uri, "/sap/bc/adt/programs/programs/zinc_sub");
        assert_eq!(reps.object_type, "PROG/P");

        // Namespaced object percent-encoding
        let ns = map_e071_to_atc_target("R3TR", "CLAS", "/NS/CL_HELPER").unwrap();
        assert_eq!(ns.uri, "/sap/bc/adt/oo/classes/%2Fns%2Fcl_helper");

        // Non-code entries return None
        assert!(map_e071_to_atc_target("R3TR", "TABL", "ZMY_TABLE").is_none());
        assert!(map_e071_to_atc_target("R3TR", "TRAN", "ZTCODE").is_none());
        assert!(map_e071_to_atc_target("LIMU", "REPT", "ZTEST_PROG").is_none());
        assert!(map_e071_to_atc_target("R3TR", "PROG", "   ").is_none());
    }

    #[test]
    fn rejects_sql_injection_and_invalid_inputs() {
        assert!(validate_user("DEVUSER", Some("ADMIN' OR '1'='1")).is_err());
        assert!(validate_user("DEVUSER", Some("USER;DROP")).is_err());
        assert!(validate_user("DEVUSER", Some("TOO_LONG_USERNAME_13")).is_err());
        assert!(validate_user("DEVUSER", Some("DEV USER")).is_err());
        assert_eq!(validate_user("DEVUSER", Some("*")).unwrap(), "*");
        assert_eq!(
            validate_user("DEVUSER", Some("dev.user_1")).unwrap(),
            "DEV.USER_1"
        );
        assert_eq!(validate_user("devuser", None).unwrap(), "DEVUSER");

        assert!(validate_transport_number("DEVK900001' OR '1'='1").is_err());
        assert!(validate_transport_number("DEVK900001;").is_err());
        assert!(validate_transport_number("DEV").is_err()); // too short (< 4)
        assert!(validate_transport_number("DEVK-900001").is_err());
        assert_eq!(
            validate_transport_number(" devk900001 ").unwrap(),
            "DEVK900001"
        );

        assert!(validate_status("D' OR '1'='1").is_err());
        assert!(validate_status("X").is_err());
        assert_eq!(validate_status("r").unwrap(), "R");
        assert_eq!(validate_status("").unwrap(), "D");

        assert!(validate_category("K;DROP").is_err());
        assert!(validate_category("T").is_err());
        assert_eq!(validate_category("k").unwrap(), "K");
        assert_eq!(validate_category("").unwrap(), "ALL");
    }
}
