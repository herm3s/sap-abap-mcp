use crate::adt::atc::{encode_uri_component, AtcTarget};
use crate::adt::read::{get_inactive_objects, run_sql_query};
use crate::adt::xml::{extract_tag_text, find_elements_attrs, parse_attributes};
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtTransport};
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

fn is_datapreview_fallback_error(err: &AppError) -> bool {
    matches!(
        err,
        AppError::Http { status, .. } if matches!(*status, 400 | 403 | 404 | 405 | 501)
    )
}

fn parse_cts_timestamp(raw: &str) -> (String, String) {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 14 {
        (digits[0..8].to_string(), digits[8..14].to_string())
    } else if digits.len() >= 8 {
        (digits[0..8].to_string(), String::new())
    } else {
        (String::new(), String::new())
    }
}

fn apply_transport_filters(
    items: Vec<TransportSummary>,
    clean_user: &str,
    clean_status: &str,
    clean_category: &str,
    filter: &str,
    limit: usize,
) -> Vec<TransportSummary> {
    let filter_lower = filter.trim().to_ascii_lowercase();
    let mut out: Vec<TransportSummary> = items
        .into_iter()
        .filter(|item| {
            if clean_user != "*" && !item.owner.eq_ignore_ascii_case(clean_user) {
                return false;
            }
            if clean_status != "ALL" && !item.status_code.eq_ignore_ascii_case(clean_status) {
                return false;
            }
            if clean_category != "ALL" && !item.function_code.eq_ignore_ascii_case(clean_category) {
                return false;
            }
            if !filter_lower.is_empty()
                && !item.number.to_ascii_lowercase().contains(&filter_lower)
                && !item
                    .description
                    .to_ascii_lowercase()
                    .contains(&filter_lower)
            {
                return false;
            }
            true
        })
        .collect();

    out.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then_with(|| b.time.cmp(&a.time))
            .then_with(|| b.number.cmp(&a.number))
    });
    out.truncate(limit);
    out
}

fn parse_cts_req_headers_xml(xml: &str) -> Vec<TransportSummary> {
    static HEADER_RE: OnceLock<Regex> = OnceLock::new();
    let re = HEADER_RE
        .get_or_init(|| Regex::new(r"(?is)<CTS_REQ_HEADER\b[^>]*>(.*?)</CTS_REQ_HEADER>").unwrap());

    re.captures_iter(xml)
        .filter_map(|cap| {
            let body = &cap[1];
            let number = extract_tag_text(body, "TRKORR")?.trim().to_string();
            if number.is_empty() {
                return None;
            }
            Some(TransportSummary {
                number,
                function_code: extract_tag_text(body, "TRFUNCTION").unwrap_or_default(),
                status_code: extract_tag_text(body, "TRSTATUS").unwrap_or_default(),
                target: extract_tag_text(body, "TARSYSTEM").unwrap_or_default(),
                owner: extract_tag_text(body, "AS4USER").unwrap_or_default(),
                date: extract_tag_text(body, "AS4DATE").unwrap_or_default(),
                time: extract_tag_text(body, "AS4TIME").unwrap_or_default(),
                description: extract_tag_text(body, "AS4TEXT").unwrap_or_default(),
            })
        })
        .collect()
}

fn parse_tm_request_summaries(xml: &str) -> Vec<TransportSummary> {
    find_elements_attrs(xml, "request")
        .into_iter()
        .filter_map(|attrs| {
            let number = attrs.get("number").cloned().unwrap_or_default();
            if number.is_empty() {
                return None;
            }
            let (date, time) = attrs
                .get("lastchanged_timestamp")
                .map(|s| parse_cts_timestamp(s))
                .unwrap_or_default();
            Some(TransportSummary {
                number,
                function_code: attrs.get("type").cloned().unwrap_or_default(),
                status_code: attrs.get("status").cloned().unwrap_or_default(),
                target: attrs.get("target").cloned().unwrap_or_default(),
                owner: attrs.get("owner").cloned().unwrap_or_default(),
                date,
                time,
                description: attrs.get("desc").cloned().unwrap_or_default(),
            })
        })
        .collect()
}

async fn list_transports_via_cts_api(
    t: &dyn AdtTransport,
    clean_user: &str,
    clean_status: &str,
    clean_category: &str,
    filter: &str,
    limit: usize,
) -> Result<Vec<TransportSummary>> {
    // Fallback 1: Modern ADT Transport Organizer endpoint (/sap/bc/adt/cts/transportrequests)
    let mut req1 = AdtRequest::get("/sap/bc/adt/cts/transportrequests")
        .with_param("targets", "true")
        .with_header(
            "Accept",
            "application/vnd.sap.adt.transportorganizer.v1+xml, application/xml, */*",
        );
    if clean_user != "*" {
        req1 = req1.with_param("user", clean_user);
    }
    if clean_status != "ALL" {
        req1 = req1.with_param("status", clean_status);
    }
    match t.request(req1).await {
        Ok(resp) if resp.status < 400 => {
            let parsed = parse_tm_request_summaries(&resp.body);
            if !parsed.is_empty() || resp.body.contains("tm:") {
                return Ok(apply_transport_filters(
                    parsed,
                    clean_user,
                    clean_status,
                    clean_category,
                    filter,
                    limit,
                ));
            }
        }
        Ok(resp) if !matches!(resp.status, 400 | 404 | 405 | 501) => {
            return Err(AppError::Http {
                status: resp.status,
                message: resp.status_text,
            });
        }
        Err(e) if !is_datapreview_fallback_error(&e) => return Err(e),
        _ => {}
    }

    // Fallback 2: Classic ECC CTS endpoint (/sap/bc/adt/cts/transports?_action=FIND)
    let trfunction = if clean_category == "ALL" {
        "*"
    } else {
        clean_category
    };
    let mut req2 = AdtRequest::get("/sap/bc/adt/cts/transports")
        .with_param("_action", "FIND")
        .with_param("trfunction", trfunction)
        .with_header("Accept", "application/vnd.sap.as+xml, application/xml, */*");
    if clean_user == "*" {
        req2 = req2.with_param("user", "*");
    } else {
        req2 = req2.with_param("user", clean_user);
    }

    let resp2 = t.request(req2).await?;
    if resp2.status >= 400 {
        return Err(AppError::Http {
            status: resp2.status,
            message: format!(
                "CTS transport list fallback failed with HTTP {}: {}",
                resp2.status, resp2.status_text
            ),
        });
    }
    let parsed = parse_cts_req_headers_xml(&resp2.body);
    Ok(apply_transport_filters(
        parsed,
        clean_user,
        clean_status,
        clean_category,
        filter,
        limit,
    ))
}

/// List top-level transport requests (`E070`/`E07T` SQL with ADT CTS API fallbacks).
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

    let transports = match run_sql_query(t, &sql, fetch_rows).await {
        Ok(mut rows) => {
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
            rows.into_iter()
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
                .collect::<Vec<_>>()
        }
        Err(e) if is_datapreview_fallback_error(&e) => {
            list_transports_via_cts_api(
                t,
                &clean_user,
                &clean_status,
                &clean_category,
                filter,
                limit,
            )
            .await?
        }
        Err(e) => return Err(e),
    };

    Ok(TransportListResult {
        user: clean_user,
        status: clean_status,
        category: clean_category,
        count: transports.len(),
        transports,
    })
}

struct RawTransportObject {
    trkorr: String,
    pgmid: String,
    object: String,
    name: String,
    lock_flag: String,
}

async fn assemble_transport_detail(
    t: &dyn AdtTransport,
    header: TransportHeader,
    tasks: Vec<TransportTask>,
    raw_objects: Vec<RawTransportObject>,
    include_inactive_check: bool,
) -> TransportDetail {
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
    let mut objects = Vec::with_capacity(raw_objects.len());
    let mut inactive_in_transport = Vec::new();
    let mut seen_inactive = HashSet::new();

    for r in raw_objects {
        let name_clean = r.name.trim().to_string();
        let upper_name = name_clean.to_ascii_uppercase();
        let first_token = name_clean
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();

        let is_inactive = include_inactive_check
            && (inactive_set.contains(&upper_name)
                || (!first_token.is_empty() && inactive_set.contains(&first_token)));

        let mapped = map_e071_to_atc_target(&r.pgmid, &r.object, &name_clean);
        let atc_checkable = mapped.is_some();

        if let Some(tgt) = mapped {
            if seen_target_uris.insert(tgt.uri.clone()) {
                atc_targets.push(tgt);
            }
        } else {
            let skip_key = format!("{}|{}|{name_clean}", r.pgmid, r.object);
            if seen_skipped.insert(skip_key) {
                skipped_objects.push(SkippedObject {
                    pgmid: r.pgmid.clone(),
                    object: r.object.clone(),
                    name: name_clean.clone(),
                });
            }
        }

        if is_inactive {
            let label = format!("{} {} {name_clean}", r.pgmid, r.object);
            if seen_inactive.insert(label.clone()) {
                inactive_in_transport.push(label);
            }
        }

        objects.push(TransportObject {
            trkorr: r.trkorr,
            pgmid: r.pgmid,
            object: r.object,
            name: name_clean,
            locked: !r.lock_flag.trim().is_empty(),
            lock_flag: r.lock_flag,
            inactive: is_inactive,
            atc_checkable,
        });
    }

    TransportDetail {
        header,
        tasks,
        objects,
        inactive_in_transport,
        atc_targets,
        skipped_objects,
    }
}

fn parse_tm_transport_detail(
    xml: &str,
    tr: &str,
) -> Result<(TransportHeader, Vec<TransportTask>, Vec<RawTransportObject>)> {
    let req_attrs = find_elements_attrs(xml, "request")
        .into_iter()
        .find(|a| {
            a.get("number")
                .map(|s| s.eq_ignore_ascii_case(tr))
                .unwrap_or(false)
        })
        .or_else(|| find_elements_attrs(xml, "request").into_iter().next())
        .ok_or_else(|| {
            AppError::Validation(format!("Transport \"{tr}\" not found in CTS response."))
        })?;

    let (date, time) = req_attrs
        .get("lastchanged_timestamp")
        .map(|s| parse_cts_timestamp(s))
        .unwrap_or_default();

    let header = TransportHeader {
        number: req_attrs
            .get("number")
            .cloned()
            .unwrap_or_else(|| tr.to_string()),
        function_code: req_attrs.get("type").cloned().unwrap_or_default(),
        status_code: req_attrs.get("status").cloned().unwrap_or_default(),
        target: req_attrs.get("target").cloned().unwrap_or_default(),
        owner: req_attrs.get("owner").cloned().unwrap_or_default(),
        date,
        time,
        parent_number: req_attrs.get("parent").cloned().unwrap_or_default(),
        description: req_attrs.get("desc").cloned().unwrap_or_default(),
    };

    let tasks: Vec<TransportTask> = find_elements_attrs(xml, "task")
        .into_iter()
        .map(|ta| {
            let (td, _) = ta
                .get("lastchanged_timestamp")
                .map(|s| parse_cts_timestamp(s))
                .unwrap_or_default();
            TransportTask {
                number: ta.get("number").cloned().unwrap_or_default(),
                function_code: ta.get("type").cloned().unwrap_or_else(|| "S".into()),
                status_code: ta.get("status").cloned().unwrap_or_default(),
                owner: ta.get("owner").cloned().unwrap_or_default(),
                date: td,
                description: ta.get("desc").cloned().unwrap_or_default(),
            }
        })
        .collect();

    // Extract abap_object items scoped per task/request so trkorr column stays accurate.
    static OBJECT_SCOPE_RE: OnceLock<Regex> = OnceLock::new();
    let scope_re = OBJECT_SCOPE_RE.get_or_init(|| {
        Regex::new(r"(?is)<(?:tm:)?(task|request)\b([^>]*)>(.*?)</(?:tm:)?(?:task|request)>")
            .unwrap()
    });
    let mut raw_objects = Vec::new();
    for cap in scope_re.captures_iter(xml) {
        let tag_kind = &cap[1];
        if tag_kind.eq_ignore_ascii_case("task") {
            let ta = parse_attributes(&cap[2]);
            let t_num = ta
                .get("number")
                .cloned()
                .unwrap_or_else(|| header.number.clone());
            for oa in find_elements_attrs(&cap[3], "abap_object") {
                let name = oa.get("name").cloned().unwrap_or_default();
                let obj = oa.get("type").cloned().unwrap_or_default();
                if name.is_empty() && obj.is_empty() {
                    continue;
                }
                raw_objects.push(RawTransportObject {
                    trkorr: t_num.clone(),
                    pgmid: oa.get("pgmid").cloned().unwrap_or_else(|| "R3TR".into()),
                    object: obj,
                    name,
                    lock_flag: oa.get("lock_status").cloned().unwrap_or_default(),
                });
            }
        }
    }
    if raw_objects.is_empty() {
        for oa in find_elements_attrs(xml, "abap_object") {
            let name = oa.get("name").cloned().unwrap_or_default();
            let obj = oa.get("type").cloned().unwrap_or_default();
            if name.is_empty() && obj.is_empty() {
                continue;
            }
            raw_objects.push(RawTransportObject {
                trkorr: oa
                    .get("request")
                    .cloned()
                    .unwrap_or_else(|| header.number.clone()),
                pgmid: oa.get("pgmid").cloned().unwrap_or_else(|| "R3TR".into()),
                object: obj,
                name,
                lock_flag: oa.get("lock_status").cloned().unwrap_or_default(),
            });
        }
    }

    Ok((header, tasks, raw_objects))
}

async fn get_transport_via_cts_api(
    t: &dyn AdtTransport,
    tr: &str,
    include_inactive_check: bool,
) -> Result<TransportDetail> {
    let encoded_tr = encode_uri_component(tr);
    let req1 = AdtRequest::get(format!("/sap/bc/adt/cts/transportrequests/{encoded_tr}"))
        .with_header(
            "Accept",
            "application/vnd.sap.adt.transportorganizer.v1+xml, application/xml, */*",
        );

    match t.request(req1).await {
        Ok(resp) if resp.status < 400 => {
            if let Ok((header, tasks, raw_objects)) = parse_tm_transport_detail(&resp.body, tr) {
                return Ok(assemble_transport_detail(
                    t,
                    header,
                    tasks,
                    raw_objects,
                    include_inactive_check,
                )
                .await);
            }
        }
        Ok(resp) if !matches!(resp.status, 400 | 404 | 405 | 501) => {
            return Err(AppError::Http {
                status: resp.status,
                message: resp.status_text,
            });
        }
        Err(e) if !is_datapreview_fallback_error(&e) => return Err(e),
        _ => {}
    }

    // Classic ECC CTS fallback only gives request headers via FIND.
    let req2 = AdtRequest::get("/sap/bc/adt/cts/transports")
        .with_param("_action", "FIND")
        .with_param("trfunction", "*")
        .with_param("user", "*")
        .with_header("Accept", "application/vnd.sap.as+xml, application/xml, */*");
    let resp2 = t.request(req2).await?;
    if resp2.status >= 400 {
        return Err(AppError::Http {
            status: resp2.status,
            message: format!(
                "CTS transport detail fallback failed with HTTP {}",
                resp2.status
            ),
        });
    }

    let found = parse_cts_req_headers_xml(&resp2.body)
        .into_iter()
        .find(|h| h.number.eq_ignore_ascii_case(tr))
        .ok_or_else(|| {
            AppError::Validation(format!(
                "Transport \"{tr}\" was not found via CTS FIND fallback (on this ECC system, E071 object list also requires SAP datapreview SQL access)."
            ))
        })?;

    let header = TransportHeader {
        number: found.number,
        function_code: found.function_code,
        status_code: found.status_code,
        target: found.target,
        owner: found.owner,
        date: found.date,
        time: found.time,
        parent_number: String::new(),
        description: found.description,
    };

    Ok(assemble_transport_detail(t, header, Vec::new(), Vec::new(), include_inactive_check).await)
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

    let meta_rows = match run_sql_query(t, &header_sql, 100).await {
        Ok(rows) => rows,
        Err(e) if is_datapreview_fallback_error(&e) => {
            return get_transport_via_cts_api(t, &tr, include_inactive_check).await;
        }
        Err(e) => return Err(e),
    };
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

    let raw_objects = obj_rows
        .into_iter()
        .map(|r| RawTransportObject {
            trkorr: col(&r, "TRKORR"),
            pgmid: col(&r, "PGMID"),
            object: col(&r, "OBJECT"),
            name: col(&r, "OBJ_NAME"),
            lock_flag: col(&r, "LOCKFLAG"),
        })
        .collect();

    Ok(assemble_transport_detail(t, header, tasks, raw_objects, include_inactive_check).await)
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

    struct StubCtsTransport {
        supports_transportrequests: bool,
    }

    #[async_trait::async_trait]
    impl AdtTransport for StubCtsTransport {
        async fn request(&self, req: AdtRequest) -> Result<crate::transport::AdtResponse> {
            use crate::transport::AdtResponse;
            if req.url.contains("datapreview/freestyle") {
                return Err(AppError::Http {
                    status: 403,
                    message: "Forbidden datapreview".into(),
                });
            }
            if req.url == "/sap/bc/adt/cts/transportrequests" {
                if !self.supports_transportrequests {
                    return Err(AppError::Http {
                        status: 404,
                        message: "Not found".into(),
                    });
                }
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: r#"<tm:root xmlns:tm="http://www.sap.com/cts/adt/tm"><tm:workbench><tm:modifiable><tm:request tm:number="DEVK900123" tm:type="K" tm:status="D" tm:owner="DEVUSER" tm:target="QAS" tm:desc="Modern CTS TR" tm:lastchanged_timestamp="20261204101500"/></tm:modifiable></tm:workbench></tm:root>"#.into(),
                });
            }
            if req.url == "/sap/bc/adt/cts/transportrequests/DEVK900123" {
                if !self.supports_transportrequests {
                    return Err(AppError::Http {
                        status: 404,
                        message: "Not found".into(),
                    });
                }
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: r#"<tm:request tm:number="DEVK900123" tm:type="K" tm:status="D" tm:owner="DEVUSER" tm:target="QAS" tm:desc="Modern CTS TR" tm:lastchanged_timestamp="20261204101500"><tm:task tm:number="DEVK900124" tm:type="S" tm:status="D" tm:owner="DEVUSER" tm:desc="Task 1"><tm:abap_object tm:pgmid="R3TR" tm:type="PROG" tm:name="ZMY_REP" tm:lock_status="X"/></tm:task></tm:request>"#.into(),
                });
            }
            if req.url == "/sap/bc/adt/cts/transports" {
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: r#"<asx:abap xmlns:asx="http://www.sap.com/abapxml"><asx:values><DATA><CTS_REQ_HEADER><TRKORR>DEVK900010</TRKORR><TRFUNCTION>K</TRFUNCTION><TRSTATUS>D</TRSTATUS><TARSYSTEM>QAS</TARSYSTEM><AS4USER>DEVUSER</AS4USER><AS4DATE>2026-12-01</AS4DATE><AS4TIME>09:00:00</AS4TIME><AS4TEXT>ECC Workbench TR</AS4TEXT></CTS_REQ_HEADER></DATA></asx:values></asx:abap>"#.into(),
                });
            }
            Ok(AdtResponse {
                status: 200,
                status_text: "OK".into(),
                headers: HashMap::new(),
                body: String::new(),
            })
        }

        async fn close(&self) {}
    }

    #[tokio::test]
    async fn falls_back_to_cts_transportrequests_and_ecc_cts_find() {
        let modern = StubCtsTransport {
            supports_transportrequests: true,
        };
        let list_modern = list_transports(&modern, "DEVUSER", None, "D", "K", "", 10)
            .await
            .unwrap();
        assert_eq!(list_modern.count, 1);
        assert_eq!(list_modern.transports[0].number, "DEVK900123");

        let detail_modern = get_transport(&modern, "DEVK900123", false).await.unwrap();
        assert_eq!(detail_modern.tasks.len(), 1);
        assert_eq!(detail_modern.objects.len(), 1);
        assert_eq!(detail_modern.atc_targets.len(), 1);
        assert_eq!(detail_modern.atc_targets[0].name, "ZMY_REP");

        let ecc = StubCtsTransport {
            supports_transportrequests: false,
        };
        let list_ecc = list_transports(&ecc, "DEVUSER", Some("*"), "D", "ALL", "ecc", 10)
            .await
            .unwrap();
        assert_eq!(list_ecc.count, 1);
        assert_eq!(list_ecc.transports[0].number, "DEVK900010");

        let detail_ecc = get_transport(&ecc, "DEVK900010", false).await.unwrap();
        assert_eq!(detail_ecc.header.owner, "DEVUSER");
        assert_eq!(detail_ecc.header.description, "ECC Workbench TR");
    }
}
