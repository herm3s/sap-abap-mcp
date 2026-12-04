use crate::adt::xml::{escape_xml_attr, parse_attributes, unescape_xml};
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtResponse, AdtTransport};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const PREFERRED_ADT_TYPES: &[&str] = &[
    "PROG/P", "CLAS/OC", "INTF/OI", "FUGR/F", "PROG/I", "DDLS/DF", "BDEF/BDO", "DEVC/K",
];

fn valid_abap_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?:/[A-Z0-9_]{1,8}/)?[A-Z0-9_$]{1,40}$").unwrap())
}

fn veri_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^VERI_").unwrap())
}

fn property_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<property\b([^>]*)/?>").unwrap())
}

fn reason_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<reason\b([^>]*)/?>").unwrap())
}

fn total_item_count_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)<nameditem:totalItemCount>(\d+)</nameditem:totalItemCount>").unwrap()
    })
}

fn named_item_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)<nameditem:namedItem>\s*<nameditem:name>([^<]*)</nameditem:name>\s*(?:<nameditem:description>([^<]*)</nameditem:description>|<nameditem:description\s*/>)",
        )
        .unwrap()
    })
}

fn object_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<adtcore:objectReference\b([^>]*)/?>").unwrap())
}

fn worklist_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<atcworklist:worklist\b([^>]*)>").unwrap())
}

fn atc_object_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<atcobject:object\b([^>]*?)(?:/>|>(.*?)</atcobject:object>)").unwrap()
    })
}

fn atc_finding_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<atcfinding:finding\b([^>]*?)(?:/>|>(.*?)</atcfinding:finding>)").unwrap()
    })
}

fn atom_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<atom:link\b([^>]*)/?>").unwrap())
}

fn start_loc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)start=(\d+)(?:,(\d+))?").unwrap())
}

fn check_message_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<chkrun:checkMessage\b([^>]*?)(?:/>|>(.*?)</chkrun:checkMessage>)")
            .unwrap()
    })
}

fn style_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<style[\s\S]*?</style>").unwrap())
}

fn html_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap())
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn cannot_suppress_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)cannot be hidden using a pragma or pseudo[-–]comment").unwrap()
    })
}

fn suppress_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:#EC\s+[A-Z0-9_]+|##[A-Z0-9_]+)").unwrap())
}

fn run_timestamp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)<atcworklist:worklistTimestamp>([^<]+)</atcworklist:worklistTimestamp>")
            .unwrap()
    })
}

fn attr_timestamp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)timestamp="([^"]+)""#).unwrap())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExemptionReason {
    pub id: String,
    pub title: String,
    pub justification_mandatory: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AtcCustomizing {
    pub system_check_variant: String,
    pub ci_check_flavour: bool,
    pub properties: HashMap<String, String>,
    pub exemption_reasons: Vec<ExemptionReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtcVariant {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AtcVariantList {
    pub total_on_system: usize,
    pub returned_count: usize,
    pub system_default: String,
    pub variants: Vec<AtcVariant>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtcTarget {
    pub uri: String,
    pub name: String,
    pub object_type: String,
    pub package_name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtcCounts {
    pub priority1: usize,
    pub priority2: usize,
    pub priority3: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtcFinding {
    pub object_name: String,
    pub object_type: String,
    pub package_name: String,
    pub author: String,
    pub priority: u8,
    pub check_id: String,
    pub check_title: String,
    pub message_id: String,
    pub message_title: String,
    pub exemption_approval: String,
    pub exemption_kind: String,
    pub location: String,
    pub source_uri: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub doc_uri: String,
    pub suppress_hint: String,
    pub cannot_suppress: bool,
    pub code_line: String,
    pub syntax_detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ParsedWorklist {
    pub worklist_id: String,
    pub timestamp: String,
    pub object_set_is_complete: bool,
    pub counts: AtcCounts,
    pub findings: Vec<AtcFinding>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AtcCheckResult {
    pub title: String,
    pub subtitle_lines: Vec<String>,
    pub worklist_id: String,
    pub timestamp: String,
    pub check_variant: String,
    pub target: Option<AtcTarget>,
    pub targets: Vec<AtcTarget>,
    pub counts: AtcCounts,
    pub findings: Vec<AtcFinding>,
}

/// Percent-encode a single URI path segment matching JS `encodeURIComponent`.
pub(crate) fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(*b as char),
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

fn ensure_success(resp: AdtResponse) -> Result<AdtResponse> {
    if resp.status >= 400 {
        let msg = extract_error_message(&resp.body, &resp.status_text);
        return Err(AppError::Http {
            status: resp.status,
            message: msg,
        });
    }
    Ok(resp)
}

fn extract_error_message(body: &str, fallback: &str) -> String {
    static MSG_RE: OnceLock<Regex> = OnceLock::new();
    let re = MSG_RE.get_or_init(|| Regex::new(r"(?is)<message[^>]*>([^<]*)</message>").unwrap());
    if let Some(cap) = re.captures(body) {
        let trimmed = unescape_xml(&cap[1]).trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    let stripped = html_tag_re().replace_all(body, " ");
    let collapsed = whitespace_re().replace_all(&stripped, " ");
    let trimmed = collapsed.trim();
    if !trimmed.is_empty() {
        trimmed.chars().take(300).collect()
    } else if !fallback.is_empty() {
        fallback.to_string()
    } else {
        "ADT request failed".to_string()
    }
}

fn object_type_prefix(key: &str) -> Option<&'static str> {
    match key {
        "PROG" | "PROGRAM" | "REPORT" | "PROG/P" => Some("/sap/bc/adt/programs/programs/"),
        "INCL" | "INCLUDE" | "PROG/I" => Some("/sap/bc/adt/programs/includes/"),
        "CLAS" | "CLASS" | "CLAS/OC" => Some("/sap/bc/adt/oo/classes/"),
        "INTF" | "INTERFACE" | "INTF/OI" => Some("/sap/bc/adt/oo/interfaces/"),
        "FUGR" | "FUGR/F" => Some("/sap/bc/adt/functions/groups/"),
        "DDLS" | "DDLS/DF" => Some("/sap/bc/adt/ddic/ddl/sources/"),
        "BDEF" | "BDEF/BDO" => Some("/sap/bc/adt/bo/behaviordefinitions/"),
        "DEVC" | "PACKAGE" | "DEVC/K" => Some("/sap/bc/adt/packages/"),
        _ => None,
    }
}

fn normalize_object_root_uri(source_or_object_uri: &str) -> String {
    let clean = source_or_object_uri.split('#').next().unwrap_or("");
    let without_main = if clean.to_ascii_lowercase().ends_with("/source/main") {
        &clean[..clean.len() - "/source/main".len()]
    } else {
        clean
    };
    static INC_RE: OnceLock<Regex> = OnceLock::new();
    let inc_re = INC_RE.get_or_init(|| Regex::new(r"(?i)/includes/[^/]+$").unwrap());
    inc_re.replace(without_main, "").to_string()
}

/// Read ATC system customizing settings (`GET /sap/bc/adt/atc/customizing`).
pub async fn get_customizing(t: &dyn AdtTransport) -> Result<AtcCustomizing> {
    let resp = ensure_success(
        t.request(
            AdtRequest::get("/sap/bc/adt/atc/customizing")
                .with_header("Accept", "application/xml, */*"),
        )
        .await?,
    )?;

    let mut props = HashMap::new();
    for cap in property_tag_re().captures_iter(&resp.body) {
        let attrs = parse_attributes(&cap[1]);
        if let Some(name) = attrs.get("name").filter(|s| !s.is_empty()) {
            props.insert(
                name.clone(),
                attrs.get("value").cloned().unwrap_or_default(),
            );
        }
    }

    let mut exemption_reasons = Vec::new();
    for cap in reason_tag_re().captures_iter(&resp.body) {
        let attrs = parse_attributes(&cap[1]);
        if let Some(id) = attrs.get("id").filter(|s| !s.is_empty()) {
            exemption_reasons.push(ExemptionReason {
                id: id.clone(),
                title: attrs.get("title").cloned().unwrap_or_default(),
                justification_mandatory: attrs
                    .get("justificationMandatory")
                    .map(|v| v == "true")
                    .unwrap_or(false),
            });
        }
    }

    let system_check_variant = props.get("systemCheckVariant").cloned().unwrap_or_default();
    let ci_check_flavour = props
        .get("ciCheckFlavour")
        .map(|v| v == "true")
        .unwrap_or(false);

    Ok(AtcCustomizing {
        system_check_variant,
        ci_check_flavour,
        properties: props,
        exemption_reasons,
    })
}

/// List available ATC / Code Inspector check variants (`GET /sap/bc/adt/atc/variants?maxItemCount=300`).
pub async fn list_variants(
    t: &dyn AdtTransport,
    filter: &str,
    include_veri: bool,
) -> Result<AtcVariantList> {
    let system_default = match get_customizing(t).await {
        Ok(c) => c.system_check_variant,
        Err(_) => String::new(),
    };

    let resp = ensure_success(
        t.request(
            AdtRequest::get("/sap/bc/adt/atc/variants")
                .with_param("maxItemCount", "300")
                .with_header("Accept", "application/xml, */*"),
        )
        .await?,
    )?;

    let total_parsed = total_item_count_re()
        .captures(&resp.body)
        .and_then(|c| c[1].parse::<usize>().ok())
        .unwrap_or(0);

    let mut all = Vec::new();
    for cap in named_item_re().captures_iter(&resp.body) {
        let name = unescape_xml(&cap[1]);
        let description = cap
            .get(2)
            .map(|m| unescape_xml(m.as_str()))
            .unwrap_or_default();
        all.push(AtcVariant { name, description });
    }

    let filter_lower = filter.trim().to_ascii_lowercase();
    let mut filtered: Vec<AtcVariant> = all
        .iter()
        .filter(|item| {
            if !include_veri && veri_prefix_re().is_match(&item.name) {
                return false;
            }
            if !filter_lower.is_empty() {
                return item.name.to_ascii_lowercase().contains(&filter_lower)
                    || item
                        .description
                        .to_ascii_lowercase()
                        .contains(&filter_lower);
            }
            true
        })
        .cloned()
        .collect();

    filtered.sort_by(|a, b| {
        let a_custom = if a.name.starts_with('Z')
            || a.name.starts_with('z')
            || a.name.starts_with('Y')
            || a.name.starts_with('y')
        {
            0u8
        } else {
            1u8
        };
        let b_custom = if b.name.starts_with('Z')
            || b.name.starts_with('z')
            || b.name.starts_with('Y')
            || b.name.starts_with('y')
        {
            0u8
        } else {
            1u8
        };
        a_custom
            .cmp(&b_custom)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    let total_on_system = if total_parsed > 0 {
        total_parsed
    } else {
        all.len()
    };

    Ok(AtcVariantList {
        total_on_system,
        returned_count: filtered.len(),
        system_default,
        variants: filtered,
    })
}

/// Resolve an ABAP object name/type/URI to an ADT URI suitable for ATC runs.
pub async fn resolve_object_uri(
    t: &dyn AdtTransport,
    object_name: Option<&str>,
    object_type: Option<&str>,
    object_uri: Option<&str>,
) -> Result<AtcTarget> {
    if let Some(uri) = object_uri.map(str::trim).filter(|s| !s.is_empty()) {
        if !uri.starts_with("/sap/bc/adt/") {
            return Err(AppError::Validation(format!(
                "Invalid ADT URI \"{uri}\": must start with /sap/bc/adt/"
            )));
        }
        let base_name = uri.rsplit('/').next().unwrap_or("");
        let resolved_name = object_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(base_name)
            .to_ascii_uppercase();
        return Ok(AtcTarget {
            uri: uri.to_string(),
            name: resolved_name,
            object_type: object_type
                .map(str::trim)
                .unwrap_or("")
                .to_ascii_uppercase(),
            package_name: String::new(),
            description: String::new(),
        });
    }

    let clean_name = object_name.map(str::trim).unwrap_or("");
    if clean_name.is_empty() {
        return Err(AppError::Validation(
            "Either object_name or object_uri is required.".to_string(),
        ));
    }

    if let Some(ot) = object_type.map(str::trim).filter(|s| !s.is_empty()) {
        let key = ot.to_ascii_uppercase();
        let prefix = object_type_prefix(&key).ok_or_else(|| {
            AppError::Validation(format!(
                "Unsupported object_type \"{ot}\". Supported: PROG, INCL, CLAS, INTF, FUGR, DDLS, BDEF, DEVC (or omit object_type to auto-resolve)."
            ))
        })?;
        if !valid_abap_name_re().is_match(clean_name) {
            return Err(AppError::Validation(format!(
                "Invalid ABAP object name \"{clean_name}\"."
            )));
        }
        return Ok(AtcTarget {
            uri: format!(
                "{prefix}{}",
                encode_uri_component(&clean_name.to_ascii_lowercase())
            ),
            name: clean_name.to_ascii_uppercase(),
            object_type: key,
            package_name: String::new(),
            description: String::new(),
        });
    }

    let upper_name = clean_name.to_ascii_uppercase();
    let resp = ensure_success(
        t.request(
            AdtRequest::get("/sap/bc/adt/repository/informationsystem/search")
                .with_param("operation", "quickSearch")
                .with_param("query", &upper_name)
                .with_param("maxResults", "20")
                .with_header("Accept", "application/xml, */*"),
        )
        .await?,
    )?;

    let mut refs = Vec::new();
    for cap in object_ref_re().captures_iter(&resp.body) {
        let attrs = parse_attributes(&cap[1]);
        let uri = attrs.get("uri").cloned().unwrap_or_default();
        let name = attrs.get("name").cloned().unwrap_or_default();
        if !uri.is_empty() && !name.is_empty() {
            refs.push(AtcTarget {
                uri,
                object_type: attrs
                    .get("type")
                    .map(|s| s.to_ascii_uppercase())
                    .unwrap_or_default(),
                name: name.to_ascii_uppercase(),
                package_name: attrs.get("packageName").cloned().unwrap_or_default(),
                description: attrs.get("description").cloned().unwrap_or_default(),
            });
        }
    }

    let exact: Vec<AtcTarget> = refs
        .iter()
        .filter(|r| r.name == upper_name)
        .cloned()
        .collect();
    let mut candidates = if !exact.is_empty() { exact } else { refs };

    if candidates.is_empty() {
        return Err(AppError::Validation(format!(
            "ABAP object \"{clean_name}\" not found via ADT quickSearch."
        )));
    }

    candidates.sort_by_key(|c| {
        if let Some(pos) = PREFERRED_ADT_TYPES.iter().position(|&p| p == c.object_type) {
            pos
        } else if c.object_type == "TRAN/T" {
            999
        } else {
            100
        }
    });

    Ok(candidates.into_iter().next().unwrap())
}

/// Parse ATC worklist XML into structured findings and summary counts.
pub fn parse_worklist_xml(xml: &str) -> ParsedWorklist {
    let wl_attrs = worklist_tag_re()
        .captures(xml)
        .map(|c| parse_attributes(&c[1]))
        .unwrap_or_default();

    let mut findings = Vec::new();

    for obj_cap in atc_object_re().captures_iter(xml) {
        let obj_attrs = parse_attributes(&obj_cap[1]);
        let obj_body = obj_cap.get(2).map(|m| m.as_str()).unwrap_or("");

        for f_cap in atc_finding_re().captures_iter(obj_body) {
            let fa = parse_attributes(&f_cap[1]);
            let f_body = f_cap.get(2).map(|m| m.as_str()).unwrap_or("");

            let mut doc_uri = String::new();
            for link_cap in atom_link_re().captures_iter(f_body) {
                let la = parse_attributes(&link_cap[1]);
                if la.get("rel").map(|s| s.as_str())
                    == Some("http://www.sap.com/adt/relations/documentation")
                {
                    if let Some(href) = la.get("href").filter(|s| !s.is_empty()) {
                        doc_uri = href.clone();
                        break;
                    }
                }
            }

            let location = fa.get("location").cloned().unwrap_or_default();
            let mut split_loc = location.splitn(2, '#');
            let source_uri = split_loc.next().unwrap_or("").to_string();
            let frag = split_loc.next().unwrap_or("");

            let (line, column) = if let Some(sc) = start_loc_re().captures(frag) {
                let l = sc[1].parse::<usize>().ok();
                let c = sc.get(2).and_then(|m| m.as_str().parse::<usize>().ok());
                (l, c)
            } else {
                (None, None)
            };

            let priority = fa
                .get("priority")
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|&p| p > 0)
                .unwrap_or(3);

            findings.push(AtcFinding {
                object_name: obj_attrs.get("name").cloned().unwrap_or_default(),
                object_type: obj_attrs
                    .get("objectTypeId")
                    .or_else(|| obj_attrs.get("type"))
                    .cloned()
                    .unwrap_or_default(),
                package_name: obj_attrs.get("packageName").cloned().unwrap_or_default(),
                author: obj_attrs.get("author").cloned().unwrap_or_default(),
                priority,
                check_id: fa.get("checkId").cloned().unwrap_or_default(),
                check_title: fa.get("checkTitle").cloned().unwrap_or_default(),
                message_id: fa.get("messageId").cloned().unwrap_or_default(),
                message_title: fa.get("messageTitle").cloned().unwrap_or_default(),
                exemption_approval: fa.get("exemptionApproval").cloned().unwrap_or_default(),
                exemption_kind: fa.get("exemptionKind").cloned().unwrap_or_default(),
                location,
                source_uri,
                line,
                column,
                doc_uri,
                suppress_hint: String::new(),
                cannot_suppress: false,
                code_line: String::new(),
                syntax_detail: String::new(),
            });
        }
    }

    findings.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.object_name.cmp(&b.object_name))
            .then_with(|| a.line.unwrap_or(0).cmp(&b.line.unwrap_or(0)))
    });

    let mut counts = AtcCounts {
        priority1: 0,
        priority2: 0,
        priority3: 0,
        total: findings.len(),
    };
    for f in &findings {
        match f.priority {
            1 => counts.priority1 += 1,
            2 => counts.priority2 += 1,
            _ => counts.priority3 += 1,
        }
    }

    ParsedWorklist {
        worklist_id: wl_attrs.get("id").cloned().unwrap_or_default(),
        timestamp: wl_attrs.get("timestamp").cloned().unwrap_or_default(),
        object_set_is_complete: wl_attrs
            .get("objectSetIsComplete")
            .map(|v| v == "true")
            .unwrap_or(false),
        counts,
        findings,
    }
}

/// Optionally enrich findings with source code lines, syntax check details,
/// and suppress/pseudo-comment hints from ATC documentation.
pub async fn enrich_findings(
    t: &dyn AdtTransport,
    findings: &mut [AtcFinding],
    include_code_snippets: bool,
    include_doc_hints: bool,
) {
    if findings.is_empty() {
        return;
    }

    if include_code_snippets {
        let mut distinct_uris = Vec::new();
        let mut seen = HashSet::new();
        for f in findings.iter() {
            if !f.source_uri.is_empty() && seen.insert(f.source_uri.clone()) {
                distinct_uris.push(f.source_uri.clone());
                if distinct_uris.len() >= 10 {
                    break;
                }
            }
        }

        let mut source_lines_map: HashMap<String, Vec<String>> = HashMap::new();
        for src_uri in distinct_uris {
            if let Ok(resp) = t
                .request(AdtRequest::get(&src_uri).with_header("Accept", "text/plain"))
                .await
            {
                if resp.status < 400 {
                    let lines: Vec<String> = resp.body.lines().map(|l| l.to_string()).collect();
                    source_lines_map.insert(src_uri, lines);
                }
            }
        }

        for f in findings.iter_mut() {
            if let Some(line_num) = f.line.filter(|&l| l > 0) {
                if let Some(lines) = source_lines_map.get(&f.source_uri) {
                    if let Some(text) = lines.get(line_num - 1) {
                        f.code_line = text.trim().to_string();
                    }
                }
            }
        }
    }

    // Expand opaque Syntax Check messages via abapCheckRun
    let opaque_indices: Vec<usize> = findings
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.check_title == "Syntax Check"
                && f.message_title == f.message_id
                && !f.source_uri.is_empty()
                && f.line.is_some()
        })
        .map(|(i, _)| i)
        .collect();

    if !opaque_indices.is_empty() {
        let mut parent_uris = Vec::new();
        let mut seen_parents = HashSet::new();
        for &idx in &opaque_indices {
            let root = normalize_object_root_uri(&findings[idx].source_uri);
            if !root.is_empty() && seen_parents.insert(root.clone()) {
                parent_uris.push(root);
                if parent_uris.len() >= 5 {
                    break;
                }
            }
        }

        let mut syntax_by_line: HashMap<usize, String> = HashMap::new();
        for obj_uri in parent_uris {
            let chk_body = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <chkrun:checkObjectList xmlns:chkrun=\"http://www.sap.com/adt/checkrun\" xmlns:adtcore=\"http://www.sap.com/adt/core\">\n\
                   <chkrun:checkObject adtcore:uri=\"{}\" chkrun:version=\"active\"/>\n\
                 </chkrun:checkObjectList>",
                escape_xml_attr(&obj_uri)
            );
            if let Ok(chk_resp) = t
                .request(
                    AdtRequest::post("/sap/bc/adt/checkruns")
                        .with_param("reporters", "abapCheckRun")
                        .with_header("Content-Type", "application/vnd.sap.adt.checkobjects+xml")
                        .with_header(
                            "Accept",
                            "application/vnd.sap.checkmessages+xml, application/xml, */*",
                        )
                        .with_body(chk_body),
                )
                .await
            {
                if chk_resp.status < 400 {
                    for cap in check_message_re().captures_iter(&chk_resp.body) {
                        let attrs = parse_attributes(&cap[1]);
                        if let (Some(uri), Some(short_text)) =
                            (attrs.get("uri"), attrs.get("shortText"))
                        {
                            if let Some(lc) = start_loc_re().captures(uri) {
                                if let Ok(line_num) = lc[1].parse::<usize>() {
                                    syntax_by_line.insert(line_num, short_text.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        for idx in opaque_indices {
            if let Some(line_num) = findings[idx].line {
                if let Some(detail) = syntax_by_line.get(&line_num) {
                    findings[idx].syntax_detail = detail.clone();
                }
            }
        }
    }

    if include_doc_hints {
        let mut doc_by_key: Vec<(String, String)> = Vec::new();
        let mut seen_keys = HashSet::new();
        for f in findings.iter() {
            if f.doc_uri.is_empty() {
                continue;
            }
            let key = format!("{}|{}", f.check_id, f.message_id);
            if seen_keys.insert(key.clone()) {
                doc_by_key.push((key, f.doc_uri.clone()));
                if doc_by_key.len() >= 15 {
                    break;
                }
            }
        }

        let mut doc_info_by_key: HashMap<String, (bool, Vec<String>)> = HashMap::new();
        for (key, doc_uri) in doc_by_key {
            if let Ok(doc_resp) = t
                .request(AdtRequest::get(&doc_uri).with_header("Accept", "text/html, */*"))
                .await
            {
                if doc_resp.status < 400 {
                    let no_style = style_tag_re().replace_all(&doc_resp.body, "");
                    let no_tags = html_tag_re().replace_all(&no_style, " ");
                    let unescaped = unescape_xml(&no_tags);
                    let plain = whitespace_re().replace_all(&unescaped, " ");
                    let plain_trimmed = plain.trim();

                    let cannot_suppress = cannot_suppress_re().is_match(plain_trimmed);
                    let mut tokens = Vec::new();
                    let mut seen_tokens = HashSet::new();
                    for m in suppress_token_re().find_iter(plain_trimmed) {
                        let normalized = whitespace_re().replace_all(m.as_str(), " ").to_string();
                        if seen_tokens.insert(normalized.clone()) {
                            tokens.push(normalized);
                        }
                    }
                    doc_info_by_key.insert(key, (cannot_suppress, tokens));
                }
            }
        }

        for f in findings.iter_mut() {
            let key = format!("{}|{}", f.check_id, f.message_id);
            if let Some((cannot_suppress, tokens)) = doc_info_by_key.get(&key) {
                f.cannot_suppress = *cannot_suppress;
                f.suppress_hint = if *cannot_suppress {
                    "Cannot suppress (must fix code)".to_string()
                } else {
                    tokens.join(", ")
                };
            }
        }
    }
}

/// Execute a single ATC check run across one or more ADT object targets.
#[allow(clippy::too_many_arguments)]
pub async fn run_atc_check_batch(
    t: &dyn AdtTransport,
    targets: Vec<AtcTarget>,
    check_variant: Option<&str>,
    max_verdicts: usize,
    include_exempted: bool,
    include_code_snippets: bool,
    include_doc_hints: bool,
    title: &str,
    subtitle_lines: Vec<String>,
) -> Result<AtcCheckResult> {
    if targets.is_empty() {
        return Err(AppError::Validation(
            "At least one ADT object target is required for ATC batch run.".to_string(),
        ));
    }

    let mut variant = check_variant.map(str::trim).unwrap_or("").to_string();
    if variant.is_empty() {
        variant = match get_customizing(t).await {
            Ok(c) if !c.system_check_variant.is_empty() => c.system_check_variant,
            _ => "DEFAULT".to_string(),
        };
    }

    // Step 1: Create worklist
    let wl_create = ensure_success(
        t.request(
            AdtRequest::post("/sap/bc/adt/atc/worklists")
                .with_param("checkVariant", &variant)
                .with_header("Accept", "text/plain, */*"),
        )
        .await?,
    )?;
    let worklist_id = wl_create.body.trim().to_string();
    if worklist_id.is_empty() {
        return Err(AppError::Validation(
            "SAP did not return an ATC worklistId.".to_string(),
        ));
    }

    // Step 2: Run ATC
    let clamped_verdicts = if max_verdicts == 0 {
        200
    } else {
        max_verdicts.clamp(1, 2000)
    };
    let refs_xml: String = targets
        .iter()
        .map(|tgt| {
            format!(
                "        <adtcore:objectReference adtcore:uri=\"{}\"/>",
                escape_xml_attr(&tgt.uri)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let run_body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <atc:run xmlns:atc=\"http://www.sap.com/adt/atc\" maximumVerdicts=\"{clamped_verdicts}\">\n\
           <objectSets xmlns:adtcore=\"http://www.sap.com/adt/core\">\n\
             <objectSet kind=\"inclusive\">\n\
               <adtcore:objectReferences>\n\
         {refs_xml}\n\
               </adtcore:objectReferences>\n\
             </objectSet>\n\
           </objectSets>\n\
         </atc:run>"
    );

    let run_resp = ensure_success(
        t.request(
            AdtRequest::post("/sap/bc/adt/atc/runs")
                .with_param("worklistId", &worklist_id)
                .with_header("Content-Type", "application/xml")
                .with_header("Accept", "application/xml, */*")
                .with_body(run_body),
        )
        .await?,
    )?;

    let timestamp = run_timestamp_re()
        .captures(&run_resp.body)
        .or_else(|| attr_timestamp_re().captures(&run_resp.body))
        .map(|c| c[1].trim().to_string())
        .filter(|s| !s.is_empty());

    // Step 3: Fetch worklist findings
    let mut wl_req = AdtRequest::get(format!(
        "/sap/bc/adt/atc/worklists/{}",
        encode_uri_component(&worklist_id)
    ))
    .with_param(
        "includeExemptedFindings",
        if include_exempted { "true" } else { "false" },
    )
    .with_header(
        "Accept",
        "application/atc.worklist.v1+xml, application/xml, */*",
    );
    if let Some(ts) = &timestamp {
        wl_req = wl_req.with_param("timestamp", ts);
    }

    let wl_resp = ensure_success(t.request(wl_req).await?)?;
    let mut parsed = parse_worklist_xml(&wl_resp.body);
    enrich_findings(
        t,
        &mut parsed.findings,
        include_code_snippets,
        include_doc_hints,
    )
    .await;

    let final_worklist_id = if !parsed.worklist_id.is_empty() {
        parsed.worklist_id
    } else {
        worklist_id
    };
    let final_timestamp = if !parsed.timestamp.is_empty() {
        parsed.timestamp
    } else {
        timestamp.unwrap_or_default()
    };

    Ok(AtcCheckResult {
        title: title.to_string(),
        subtitle_lines,
        worklist_id: final_worklist_id,
        timestamp: final_timestamp,
        check_variant: variant,
        target: None,
        targets,
        counts: parsed.counts,
        findings: parsed.findings,
    })
}

/// Execute an ATC check run for a single object (or package) and fetch findings.
#[allow(clippy::too_many_arguments)]
pub async fn run_atc_check(
    t: &dyn AdtTransport,
    object_name: Option<&str>,
    object_type: Option<&str>,
    object_uri: Option<&str>,
    check_variant: Option<&str>,
    max_verdicts: usize,
    include_exempted: bool,
    include_code_snippets: bool,
    include_doc_hints: bool,
) -> Result<AtcCheckResult> {
    let target = resolve_object_uri(t, object_name, object_type, object_uri).await?;
    let mut res = run_atc_check_batch(
        t,
        vec![target.clone()],
        check_variant,
        max_verdicts,
        include_exempted,
        include_code_snippets,
        include_doc_hints,
        "",
        Vec::new(),
    )
    .await?;
    res.target = Some(target);
    Ok(res)
}

/// Fetch an existing ATC worklist by ID.
pub async fn get_worklist(
    t: &dyn AdtTransport,
    worklist_id: &str,
    include_exempted: bool,
    include_code_snippets: bool,
    include_doc_hints: bool,
) -> Result<AtcCheckResult> {
    let id = worklist_id.trim();
    if id.is_empty() {
        return Err(AppError::Validation("worklist_id is required.".to_string()));
    }

    let wl_resp = ensure_success(
        t.request(
            AdtRequest::get(format!(
                "/sap/bc/adt/atc/worklists/{}",
                encode_uri_component(id)
            ))
            .with_param(
                "includeExemptedFindings",
                if include_exempted { "true" } else { "false" },
            )
            .with_header(
                "Accept",
                "application/atc.worklist.v1+xml, application/xml, */*",
            ),
        )
        .await?,
    )?;

    let mut parsed = parse_worklist_xml(&wl_resp.body);
    enrich_findings(
        t,
        &mut parsed.findings,
        include_code_snippets,
        include_doc_hints,
    )
    .await;

    let final_id = if !parsed.worklist_id.is_empty() {
        parsed.worklist_id
    } else {
        id.to_string()
    };

    Ok(AtcCheckResult {
        title: String::new(),
        subtitle_lines: Vec::new(),
        worklist_id: final_id,
        timestamp: parsed.timestamp,
        check_variant: String::new(),
        target: None,
        targets: Vec::new(),
        counts: parsed.counts,
        findings: parsed.findings,
    })
}

fn priority_label(p: u8) -> &'static str {
    match p {
        1 => "P1 (Error)",
        2 => "P2 (Warning)",
        _ => "P3 (Info)",
    }
}

fn esc_md_cell(s: &str) -> String {
    s.replace('|', "\\|")
        .replace("\r\n", " ")
        .replace('\n', " ")
}

/// Format an ATC check/worklist result as clean Markdown.
pub fn format_atc_report(result: &AtcCheckResult) -> String {
    let mut lines = Vec::new();
    if !result.title.is_empty() {
        lines.push(format!("## {}", result.title));
        for sl in &result.subtitle_lines {
            lines.push(sl.clone());
        }
    } else if let Some(target) = &result.target {
        let type_suffix = if target.object_type.is_empty() {
            String::new()
        } else {
            format!(" ({})", target.object_type)
        };
        lines.push(format!("## ATC Check: {}{}", target.name, type_suffix));
        lines.push(format!("- **URI:** `{}`", target.uri));
    } else {
        lines.push(format!("## ATC Worklist: {}", result.worklist_id));
    }

    if !result.check_variant.is_empty() {
        lines.push(format!("- **Check Variant:** `{}`", result.check_variant));
    }
    lines.push(format!("- **Worklist ID:** `{}`", result.worklist_id));
    if !result.timestamp.is_empty() {
        lines.push(format!("- **Timestamp:** {}", result.timestamp));
    }
    lines.push(format!(
        "- **Summary:** Priority 1 (Error): {}, Priority 2 (Warning): {}, Priority 3 (Info): {}, Total: {}",
        result.counts.priority1,
        result.counts.priority2,
        result.counts.priority3,
        result.counts.total
    ));
    lines.push(String::new());

    if result.findings.is_empty() {
        lines.push("No ATC findings.".to_string());
        return lines.join("\n");
    }

    lines.push(
        "| Priority | Object | Line | Check | Message | Suppress / Hint | Code |".to_string(),
    );
    lines.push("|---|---|---:|---|---|---|---|".to_string());

    for f in &result.findings {
        let msg = if !f.syntax_detail.is_empty() {
            format!("{} — {}", f.message_title, f.syntax_detail)
        } else if !f.message_title.is_empty() {
            f.message_title.clone()
        } else {
            f.message_id.clone()
        };
        let line_str = f
            .line
            .map(|l| l.to_string())
            .unwrap_or_else(|| "-".to_string());
        let hint = if f.suppress_hint.is_empty() {
            "-".to_string()
        } else if f.cannot_suppress {
            esc_md_cell(&f.suppress_hint)
        } else {
            format!("`{}`", esc_md_cell(&f.suppress_hint))
        };
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | `{}` |",
            priority_label(f.priority),
            esc_md_cell(&f.object_name),
            line_str,
            esc_md_cell(&f.check_title),
            esc_md_cell(&msg),
            hint,
            esc_md_cell(&f.code_line),
        ));
    }

    lines.join("\n")
}

/// Format ATC customizing settings as Markdown.
pub fn format_customizing(cust: &AtcCustomizing) -> String {
    let variant = if cust.system_check_variant.is_empty() {
        "(none)"
    } else {
        &cust.system_check_variant
    };
    let mut lines = vec![
        "## ATC Customizing".to_string(),
        format!("- **systemCheckVariant:** `{variant}`"),
        format!("- **ciCheckFlavour:** {}", cust.ci_check_flavour),
    ];
    if !cust.exemption_reasons.is_empty() {
        lines.push("- **Exemption Reasons:**".to_string());
        for r in &cust.exemption_reasons {
            lines.push(format!(
                "  - `{}`: {} (justificationMandatory={})",
                r.id, r.title, r.justification_mandatory
            ));
        }
    }
    lines.join("\n")
}

/// Format ATC check variants as Markdown.
pub fn format_variants(res: &AtcVariantList) -> String {
    let default_label = if res.system_default.is_empty() {
        "(none)"
    } else {
        &res.system_default
    };
    let mut lines = vec![
        format!(
            "## ATC Check Variants ({} shown / {} total on system)",
            res.returned_count, res.total_on_system
        ),
        format!("- **System Default:** `{default_label}`"),
        String::new(),
        "| Variant | Description |".to_string(),
        "|---|---|".to_string(),
    ];
    for v in &res.variants {
        let desc = esc_md_cell(&v.description);
        let tag = if !res.system_default.is_empty() && v.name == res.system_default {
            " *(default)*"
        } else {
            ""
        };
        lines.push(format!("| `{}`{tag} | {desc} |", v.name));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_WORKLIST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<atcworklist:worklist xmlns:atcworklist="http://www.sap.com/adt/atc/worklist"
    xmlns:atcobject="http://www.sap.com/adt/atc/object"
    xmlns:atcfinding="http://www.sap.com/adt/atc/finding"
    xmlns:atom="http://www.w3.org/2005/Atom"
    id="WL_2026_001"
    timestamp="20261204120000"
    objectSetIsComplete="true">
  <atcobject:object name="ZPROG_B" type="PROG/P" packageName="ZDEV" author="DEVUSER">
    <atcfinding:finding priority="3" checkId="CHK_INFO" checkTitle="Info Check"
        messageId="MSG_I1" messageTitle="Unused variable lv_x"
        location="/sap/bc/adt/programs/programs/zprog_b/source/main#start=50,4"/>
    <atcfinding:finding priority="1" checkId="CHK_SEC" checkTitle="Security Check"
        messageId="MSG_E1" messageTitle="Potential SQL injection &amp; risk"
        location="/sap/bc/adt/programs/programs/zprog_b/source/main#start=12,1">
      <atom:link rel="alternate" href="/sap/bc/adt/other"/>
      <atom:link rel="http://www.sap.com/adt/relations/documentation" href="/sap/bc/adt/documentation/atc/CHK_SEC/MSG_E1"/>
    </atcfinding:finding>
  </atcobject:object>
  <atcobject:object name="ZCL_A" objectTypeId="CLAS/OC" packageName="ZDEV" author="DEVUSER">
    <atcfinding:finding priority="2" checkId="CHK_PERF" checkTitle="Performance"
        messageId="MSG_W1" messageTitle="SELECT * inside LOOP"
        location="/sap/bc/adt/oo/classes/zcl_a/source/main#start=88,2">
      <atom:link rel="http://www.sap.com/adt/relations/documentation" href="/sap/bc/adt/documentation/atc/CHK_PERF/MSG_W1"/>
    </atcfinding:finding>
    <atcfinding:finding priority="2" checkId="CHK_PERF" checkTitle="Performance"
        messageId="MSG_W2" messageTitle="Missing ORDER BY"
        location="/sap/bc/adt/oo/classes/zcl_a/source/main#start=25"/>
  </atcobject:object>
</atcworklist:worklist>"#;

    #[test]
    fn parse_worklist_xml_extracts_metadata_counts_sorting_and_doc_uri() {
        let parsed = parse_worklist_xml(SAMPLE_WORKLIST_XML);
        assert_eq!(parsed.worklist_id, "WL_2026_001");
        assert_eq!(parsed.timestamp, "20261204120000");
        assert!(parsed.object_set_is_complete);
        assert_eq!(
            parsed.counts,
            AtcCounts {
                priority1: 1,
                priority2: 2,
                priority3: 1,
                total: 4,
            }
        );

        // Sorted by priority asc, then object_name asc, then line asc
        assert_eq!(parsed.findings[0].priority, 1);
        assert_eq!(parsed.findings[0].object_name, "ZPROG_B");
        assert_eq!(parsed.findings[0].line, Some(12));
        assert_eq!(parsed.findings[0].column, Some(1));
        assert_eq!(
            parsed.findings[0].message_title,
            "Potential SQL injection & risk"
        );
        assert_eq!(
            parsed.findings[0].doc_uri,
            "/sap/bc/adt/documentation/atc/CHK_SEC/MSG_E1"
        );

        assert_eq!(parsed.findings[1].priority, 2);
        assert_eq!(parsed.findings[1].object_name, "ZCL_A");
        assert_eq!(parsed.findings[1].line, Some(25));
        assert_eq!(parsed.findings[1].column, None);
        assert_eq!(parsed.findings[1].doc_uri, "");

        assert_eq!(parsed.findings[2].priority, 2);
        assert_eq!(parsed.findings[2].object_name, "ZCL_A");
        assert_eq!(parsed.findings[2].line, Some(88));
        assert_eq!(
            parsed.findings[2].doc_uri,
            "/sap/bc/adt/documentation/atc/CHK_PERF/MSG_W1"
        );

        assert_eq!(parsed.findings[3].priority, 3);
        assert_eq!(parsed.findings[3].object_name, "ZPROG_B");
        assert_eq!(parsed.findings[3].line, Some(50));
    }

    #[test]
    fn format_atc_report_renders_summary_and_suppress_hints() {
        let mut parsed = parse_worklist_xml(SAMPLE_WORKLIST_XML);
        parsed.findings[0].cannot_suppress = true;
        parsed.findings[0].suppress_hint = "Cannot suppress (must fix code)".to_string();
        parsed.findings[0].code_line = "SELECT * FROM (lv_tab).".to_string();

        parsed.findings[1].suppress_hint = "##SELECT_OK".to_string();
        parsed.findings[1].code_line = "SELECT * FROM mara | test.".to_string();

        let report = format_atc_report(&AtcCheckResult {
            title: String::new(),
            subtitle_lines: Vec::new(),
            worklist_id: parsed.worklist_id,
            timestamp: parsed.timestamp,
            check_variant: "ZDEFAULT".to_string(),
            target: Some(AtcTarget {
                uri: "/sap/bc/adt/programs/programs/zprog_b".to_string(),
                name: "ZPROG_B".to_string(),
                object_type: "PROG/P".to_string(),
                package_name: "ZDEV".to_string(),
                description: String::new(),
            }),
            targets: Vec::new(),
            counts: parsed.counts,
            findings: parsed.findings,
        });

        assert!(report.contains("## ATC Check: ZPROG_B (PROG/P)"));
        assert!(report.contains("- **Check Variant:** `ZDEFAULT`"));
        assert!(report.contains(
            "- **Summary:** Priority 1 (Error): 1, Priority 2 (Warning): 2, Priority 3 (Info): 1, Total: 4"
        ));
        assert!(report
            .contains("| Priority | Object | Line | Check | Message | Suppress / Hint | Code |"));
        assert!(report.contains("| P1 (Error) | ZPROG_B | 12 | Security Check | Potential SQL injection & risk | Cannot suppress (must fix code) | `SELECT * FROM (lv_tab).` |"));
        assert!(report.contains("| P2 (Warning) | ZCL_A | 25 | Performance | Missing ORDER BY | `##SELECT_OK` | `SELECT * FROM mara \\| test.` |"));
    }
}
