use crate::adt::{uri, xml};
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtResponse, AdtTransport};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

static SQL_SELECT_RE: OnceLock<Regex> = OnceLock::new();
static SQL_MUTATE_RE: OnceLock<Regex> = OnceLock::new();
static URI_START_LINE_RE: OnceLock<Regex> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub uri: String,
    pub adt_type: String,
    pub name: String,
    pub package_name: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct InactiveObject {
    pub name: String,
    pub adt_type: String,
    pub uri: String,
}

#[derive(Debug, Clone)]
pub struct CheckMessage {
    pub msg_type: String,
    pub line: Option<usize>,
    pub text: String,
}

pub(crate) fn ensure_success(resp: AdtResponse) -> Result<AdtResponse> {
    if resp.status >= 400 {
        let message = if resp.body.trim().is_empty() {
            if resp.status_text.is_empty() {
                format!("ADT request failed with status {}", resp.status)
            } else {
                resp.status_text.clone()
            }
        } else {
            xml::extract_tag_text(&resp.body, "message")
                .or_else(|| xml::extract_tag_text(&resp.body, "localizedMessage"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    let trimmed = resp.body.trim();
                    let truncated: String = trimmed.chars().take(500).collect();
                    if trimmed.chars().count() > 500 {
                        format!("{truncated}...")
                    } else {
                        truncated
                    }
                })
        };
        return Err(AppError::Http {
            status: resp.status,
            message,
        });
    }
    Ok(resp)
}

pub async fn search_objects(
    t: &dyn AdtTransport,
    query: &str,
    object_type: Option<&str>,
    max_results: usize,
) -> Result<Vec<SearchHit>> {
    let q = query.trim();
    if q.is_empty() {
        return Err(AppError::Validation("Search query cannot be empty".into()));
    }

    let mut req = AdtRequest::get("/sap/bc/adt/repository/informationsystem/search")
        .with_param("operation", "quickSearch")
        .with_param("query", q)
        .with_param("maxResults", max_results.max(1).to_string())
        .with_header("Accept", "application/xml");

    if let Some(ot) = object_type.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = match ot.to_ascii_uppercase().as_str() {
            "PROGRAM" | "REPORT" => "PROG".to_string(),
            "INCLUDE" => "INCL".to_string(),
            "CLASS" => "CLAS".to_string(),
            "INTERFACE" => "INTF".to_string(),
            "FUNCTION" | "FUNCTION_MODULE" => "FUNC".to_string(),
            "FUNCTION_GROUP" | "FUNCTIONGROUP" => "FUGR".to_string(),
            "PACKAGE" => "DEVC".to_string(),
            other => other.to_string(),
        };
        req = req.with_param("objectType", normalized);
    }

    let resp = ensure_success(t.request(req).await?)?;
    let hits = xml::find_elements_attrs(&resp.body, "objectReference")
        .into_iter()
        .filter_map(|attrs| {
            let uri = attrs.get("uri").cloned().unwrap_or_default();
            let name = attrs.get("name").cloned().unwrap_or_default();
            if uri.is_empty() && name.is_empty() {
                return None;
            }
            Some(SearchHit {
                uri,
                adt_type: attrs.get("type").cloned().unwrap_or_default(),
                name,
                package_name: attrs.get("packageName").cloned().unwrap_or_default(),
                description: attrs.get("description").cloned().unwrap_or_default(),
            })
        })
        .collect();

    Ok(hits)
}

pub async fn get_source(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    parent: Option<&str>,
    include: Option<&str>,
) -> Result<String> {
    let path = match include.map(str::trim).filter(|s| !s.is_empty()) {
        Some(inc) => {
            let kind = uri::kind_code(object_type)?;
            if kind != "CLAS" {
                return Err(AppError::Validation(format!(
                    "'include' parameter is only valid for CLAS objects, got '{kind}'"
                )));
            }
            uri::class_include_path(name, inc)?
        }
        None => uri::source_path(object_type, name, parent)?,
    };

    let req = AdtRequest::get(path).with_header("Accept", "text/plain");
    let resp = ensure_success(t.request(req).await?)?;
    Ok(resp.body)
}

pub async fn object_package(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    parent: Option<&str>,
) -> Result<Option<String>> {
    let path = uri::root_path(object_type, name, parent)?;
    let req = AdtRequest::get(path).with_header("Accept", "application/xml");
    let resp = ensure_success(t.request(req).await?)?;

    let pkg = xml::find_elements_attrs(&resp.body, "packageRef")
        .into_iter()
        .find_map(|mut attrs| attrs.remove("name"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(pkg)
}

pub async fn get_where_used(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    parent: Option<&str>,
) -> Result<String> {
    let root = uri::root_path(object_type, name, parent)?;
    let body = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<usagereferences:usageReferenceRequest xmlns:usagereferences="http://www.sap.com/adt/ris/usageReferences">"#,
        r#"<usagereferences:affectedObjects/>"#,
        r#"</usagereferences:usageReferenceRequest>"#
    );

    let req = AdtRequest::post("/sap/bc/adt/repository/informationsystem/usageReferences")
        .with_param("uri", &root)
        .with_header("Content-Type", "application/xml")
        .with_header("Accept", "application/xml")
        .with_body(body);

    let resp = ensure_success(t.request(req).await?)?;

    let mut refs = xml::find_elements_attrs(&resp.body, "adtObject");
    if refs.is_empty() {
        refs = xml::find_elements_attrs(&resp.body, "objectReference");
    }

    let lines: Vec<String> = refs
        .into_iter()
        .filter_map(|attrs| {
            let obj_name = attrs.get("name").cloned().unwrap_or_default();
            let obj_uri = attrs.get("uri").cloned().unwrap_or_default();
            if obj_name.is_empty() && obj_uri.is_empty() {
                return None;
            }
            let obj_type = attrs.get("type").cloned().unwrap_or_default();
            let pkg = attrs
                .get("packageName")
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| "-".to_string());
            let desc = attrs
                .get("description")
                .filter(|s| !s.is_empty())
                .map(|d| format!(" - {d}"))
                .unwrap_or_default();
            Some(format!(
                "- [{obj_type}] {obj_name} (pkg: {pkg}) {obj_uri}{desc}"
            ))
        })
        .collect();

    if lines.is_empty() {
        Ok(format!("No where-used references found for {root}."))
    } else {
        Ok(format!(
            "Where-used references for {root} ({} found):\n{}",
            lines.len(),
            lines.join("\n")
        ))
    }
}

pub async fn get_package_contents(
    t: &dyn AdtTransport,
    package_name: &str,
    max_objects: usize,
) -> Result<String> {
    let trimmed = package_name.trim();
    if !uri::is_valid_abap_name(trimmed) {
        return Err(AppError::Validation(format!(
            "Invalid ABAP package name: '{package_name}'"
        )));
    }
    let pkg = trimmed.to_ascii_uppercase();

    let req = AdtRequest::post("/sap/bc/adt/repository/nodestructure")
        .with_param("parent_name", &pkg)
        .with_param("parent_tech_name", &pkg)
        .with_param("parent_type", "DEVC/K")
        .with_param("withShortDescriptions", "true")
        .with_header("Accept", "application/vnd.sap.as+xml");

    let resp = ensure_success(t.request(req).await?)?;
    let nodes = xml::find_elements_with_body(&resp.body, "SEU_ADT_REPOSITORY_OBJ_NODE");
    let limit = max_objects.max(1);

    let mut lines = Vec::new();
    for (_, node_body) in &nodes {
        let obj_name = xml::extract_tag_text(node_body, "OBJECT_NAME").unwrap_or_default();
        let obj_type = xml::extract_tag_text(node_body, "OBJECT_TYPE").unwrap_or_default();
        let obj_uri = xml::extract_tag_text(node_body, "OBJECT_URI").unwrap_or_default();
        let desc = xml::extract_tag_text(node_body, "DESCRIPTION")
            .or_else(|| xml::extract_tag_text(node_body, "OBJECT_SHORT_TEXT"))
            .unwrap_or_default();
        if obj_name.is_empty() && obj_uri.is_empty() {
            continue;
        }
        if desc.is_empty() {
            lines.push(format!("- [{obj_type}] {obj_name} ({obj_uri})"));
        } else {
            lines.push(format!("- [{obj_type}] {obj_name} - {desc} ({obj_uri})"));
        }
        if lines.len() >= limit {
            break;
        }
    }

    if lines.is_empty() {
        Ok(format!("No objects found in package {pkg}."))
    } else {
        Ok(format!(
            "Package {pkg} contents ({} shown):\n{}",
            lines.len(),
            lines.join("\n")
        ))
    }
}

pub async fn run_sql_query(
    t: &dyn AdtTransport,
    sql: &str,
    row_number: usize,
) -> Result<Vec<HashMap<String, String>>> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("SQL query cannot be empty".into()));
    }

    let select_re = SQL_SELECT_RE
        .get_or_init(|| Regex::new(r"(?i)^SELECT\b").expect("SQL SELECT regex must compile"));
    if !select_re.is_match(trimmed) {
        return Err(AppError::Validation(
            "Only read-only SELECT statements are permitted".into(),
        ));
    }

    if trimmed.contains(';') {
        return Err(AppError::Validation(
            "SQL query must not contain ';' statement terminators".into(),
        ));
    }

    let mutate_re = SQL_MUTATE_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(INSERT|UPDATE|DELETE|DROP|ALTER|TRUNCATE|CREATE|MERGE|GRANT|REVOKE|EXEC|EXECUTE)\b")
            .expect("SQL mutation regex must compile")
    });
    if let Some(m) = mutate_re.find(trimmed) {
        return Err(AppError::Validation(format!(
            "SQL query contains disallowed keyword '{}'",
            m.as_str().to_ascii_uppercase()
        )));
    }

    let req = AdtRequest::post("/sap/bc/adt/datapreview/freestyle")
        .with_param("rowNumber", row_number.max(1).to_string())
        .with_header("Content-Type", "text/plain; charset=utf-8")
        .with_header("Accept", "application/vnd.sap.adt.datapreview.table.v1+xml")
        .with_body(trimmed);

    let resp = ensure_success(t.request(req).await?)?;
    Ok(xml::parse_datapreview_xml(&resp.body))
}

pub async fn read_adt_uri(t: &dyn AdtTransport, uri: &str, accept: Option<&str>) -> Result<String> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("/sap/bc/adt/")
        || trimmed.contains("..")
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(AppError::Validation(format!(
            "Invalid ADT URI '{uri}': must start with '/sap/bc/adt/' without '..' or control characters"
        )));
    }

    let accept_hdr = accept
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("application/xml, text/plain");

    let req = AdtRequest::get(trimmed).with_header("Accept", accept_hdr);
    let resp = ensure_success(t.request(req).await?)?;
    Ok(resp.body)
}

pub async fn get_inactive_objects(t: &dyn AdtTransport) -> Result<Vec<InactiveObject>> {
    let req = AdtRequest::get("/sap/bc/adt/activation/inactiveobjects").with_header(
        "Accept",
        "application/vnd.sap.adt.inactivectsobjects.v1+xml, application/xml",
    );

    let resp = ensure_success(t.request(req).await?)?;
    let mut elems = xml::find_elements_attrs(&resp.body, "object");
    if elems.is_empty() {
        elems = xml::find_elements_attrs(&resp.body, "objectReference");
    }

    let items = elems
        .into_iter()
        .filter_map(|attrs| {
            let name = attrs.get("name").cloned().unwrap_or_default();
            let adt_type = attrs.get("type").cloned().unwrap_or_default();
            let uri = attrs.get("uri").cloned().unwrap_or_default();
            if name.is_empty() && uri.is_empty() {
                return None;
            }
            Some(InactiveObject {
                name,
                adt_type,
                uri,
            })
        })
        .collect();

    Ok(items)
}

fn parse_start_line(uri_attr: &str) -> Option<usize> {
    let re = URI_START_LINE_RE
        .get_or_init(|| Regex::new(r"#start=(\d+)").expect("start line regex must compile"));
    re.captures(uri_attr)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<usize>().ok())
}

pub async fn syntax_check(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    source: Option<&str>,
    parent: Option<&str>,
    version: &str,
) -> Result<Vec<CheckMessage>> {
    let root = uri::root_path(object_type, name, parent)?;
    let ver = if version.trim().is_empty() {
        "active"
    } else {
        version.trim()
    };

    let body = if let Some(src) = source {
        let src_uri = uri::source_path(object_type, name, parent)
            .unwrap_or_else(|_| format!("{root}/source/main"));
        let b64 = BASE64.encode(src.as_bytes());
        format!(
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<chkrun:checkObjectList xmlns:chkrun="http://www.sap.com/adt/checkrun" xmlns:adtcore="http://www.sap.com/adt/core">"#,
                r#"<chkrun:checkObject adtcore:uri="{}" chkrun:version="{}">"#,
                r#"<chkrun:artifacts>"#,
                r#"<chkrun:artifact chkrun:contentType="text/plain; charset=utf-8" chkrun:uri="{}">"#,
                r#"<chkrun:content>{}</chkrun:content>"#,
                r#"</chkrun:artifact>"#,
                r#"</chkrun:artifacts>"#,
                r#"</chkrun:checkObject>"#,
                r#"</chkrun:checkObjectList>"#
            ),
            xml::escape_xml_attr(&root),
            xml::escape_xml_attr(ver),
            xml::escape_xml_attr(&src_uri),
            b64
        )
    } else {
        format!(
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<chkrun:checkObjectList xmlns:chkrun="http://www.sap.com/adt/checkrun" xmlns:adtcore="http://www.sap.com/adt/core">"#,
                r#"<chkrun:checkObject adtcore:uri="{}" chkrun:version="{}"/>"#,
                r#"</chkrun:checkObjectList>"#
            ),
            xml::escape_xml_attr(&root),
            xml::escape_xml_attr(ver),
        )
    };

    let req = AdtRequest::post("/sap/bc/adt/checkruns")
        .with_param("reporters", "abapCheckRun")
        .with_header("Content-Type", "application/vnd.sap.adt.checkobjects+xml")
        .with_header("Accept", "application/vnd.sap.adt.checkmessages+xml")
        .with_body(body);

    let resp = ensure_success(t.request(req).await?)?;
    let messages = xml::find_elements_attrs(&resp.body, "checkMessage")
        .into_iter()
        .map(|attrs| {
            let msg_type = attrs
                .get("type")
                .cloned()
                .unwrap_or_default()
                .to_ascii_uppercase();
            let text = attrs
                .get("shortText")
                .or_else(|| attrs.get("text"))
                .cloned()
                .unwrap_or_default();
            let line = attrs
                .get("line")
                .and_then(|s| s.parse::<usize>().ok())
                .or_else(|| attrs.get("uri").and_then(|u| parse_start_line(u)));
            CheckMessage {
                msg_type,
                line,
                text,
            }
        })
        .collect();

    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;

    struct StubTransport {
        responses: Mutex<Vec<AdtResponse>>,
        requests: Mutex<Vec<AdtRequest>>,
    }

    impl StubTransport {
        fn with_body(status: u16, body: &str) -> Self {
            Self {
                responses: Mutex::new(vec![AdtResponse {
                    status,
                    status_text: String::new(),
                    headers: HashMap::new(),
                    body: body.to_string(),
                }]),
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl AdtTransport for StubTransport {
        async fn request(&self, req: AdtRequest) -> Result<AdtResponse> {
            self.requests.lock().unwrap().push(req);
            Ok(self.responses.lock().unwrap().remove(0))
        }

        async fn close(&self) {}
    }

    #[tokio::test]
    async fn validates_sql_query_before_sending() {
        let t = StubTransport::with_body(200, "");
        assert!(run_sql_query(&t, "DELETE FROM mara", 10).await.is_err());
        assert!(run_sql_query(&t, "SELECT * FROM mara; DROP TABLE mara", 10)
            .await
            .is_err());
        assert!(
            run_sql_query(&t, "SELECT * FROM mara WHERE x = 1 UPDATE", 10)
                .await
                .is_err()
        );
        assert!(t.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn validates_read_adt_uri_prefix() {
        let t = StubTransport::with_body(200, "ok");
        assert!(read_adt_uri(&t, "/sap/bc/gui/sap/its", None).await.is_err());
        assert!(read_adt_uri(&t, "/sap/bc/adt/../etc/passwd", None)
            .await
            .is_err());
        assert_eq!(
            read_adt_uri(&t, "/sap/bc/adt/programs/programs/ztest", None)
                .await
                .unwrap(),
            "ok"
        );
    }

    #[tokio::test]
    async fn parses_search_and_object_package() {
        let xml = r#"
        <adtcore:objectReferences xmlns:adtcore="http://www.sap.com/adt/core">
          <adtcore:objectReference adtcore:uri="/sap/bc/adt/programs/programs/ztest" adtcore:type="PROG/P" adtcore:name="ZTEST" adtcore:packageName="ZDEV" adtcore:description="Demo"/>
        </adtcore:objectReferences>
        "#;
        let t = StubTransport::with_body(200, xml);
        let hits = search_objects(&t, "ZTEST*", Some("PROGRAM"), 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "ZTEST");
        assert_eq!(hits[0].package_name, "ZDEV");

        let pkg_xml = r#"<program:abapProgram><adtcore:packageRef adtcore:name="$TMP"/></program:abapProgram>"#;
        let t2 = StubTransport::with_body(200, pkg_xml);
        assert_eq!(
            object_package(&t2, "PROG", "ZTEST", None).await.unwrap(),
            Some("$TMP".to_string())
        );
    }
}
