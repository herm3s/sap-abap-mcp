use crate::adt::read::{self, ensure_success};
use crate::adt::{uri, xml};
use crate::config::SafetyPolicy;
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtTransport};

#[derive(Debug, Clone)]
pub struct ActivationError {
    pub text: String,
    pub line: String,
}

pub async fn lock_object(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    parent: Option<&str>,
) -> Result<String> {
    let root = uri::root_path(object_type, name, parent)?;
    let req = AdtRequest::post(root)
        .with_param("_action", "LOCK")
        .with_param("accessMode", "MODIFY")
        .stateful()
        .with_header(
            "Accept",
            "application/vnd.sap.as+xml;charset=UTF-8;dataname=com.sap.adt.lock.result;q=0.8, application/vnd.sap.as+xml;charset=UTF-8;dataname=com.sap.adt.lock.result2;q=0.9",
        );

    let resp = ensure_success(t.request(req).await?)?;
    let lock_handle = xml::extract_tag_text(&resp.body, "LOCK_HANDLE")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Http {
            status: resp.status,
            message: "ADT LOCK response did not contain a <LOCK_HANDLE>".into(),
        })?;

    Ok(lock_handle)
}

#[allow(clippy::too_many_arguments)]
pub async fn put_source(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    source: &str,
    lock_handle: &str,
    transport: Option<&str>,
    parent: Option<&str>,
    include: Option<&str>,
) -> Result<()> {
    let path = resolve_write_source_path(object_type, name, parent, include)?;

    let mut req = AdtRequest::put(path)
        .stateful()
        .with_param("lockHandle", lock_handle)
        .with_header("Content-Type", "text/plain; charset=utf-8")
        .with_body(source);

    if let Some(tr) = transport.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.with_param("corrNr", tr);
    }

    ensure_success(t.request(req).await?)?;
    Ok(())
}

pub async fn unlock_object(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    lock_handle: &str,
    parent: Option<&str>,
) -> bool {
    let Ok(root) = uri::root_path(object_type, name, parent) else {
        return false;
    };

    let req = AdtRequest::post(root)
        .with_param("_action", "UNLOCK")
        .with_param("lockHandle", lock_handle)
        .stateful();

    match t.request(req).await {
        Ok(resp) if resp.status < 400 => true,
        Ok(resp) => {
            tracing::warn!(
                status = resp.status,
                object = name,
                "Failed to unlock ABAP object"
            );
            false
        }
        Err(err) => {
            tracing::warn!(error = %err, object = name, "Error unlocking ABAP object");
            false
        }
    }
}

pub async fn activate_object(
    t: &dyn AdtTransport,
    object_type: &str,
    name: &str,
    parent: Option<&str>,
) -> Result<Vec<ActivationError>> {
    let root = uri::root_path(object_type, name, parent)?;
    let obj_name = name.trim().to_ascii_uppercase();

    let body = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<adtcore:objectReferences xmlns:adtcore="http://www.sap.com/adt/core">"#,
            r#"<adtcore:objectReference adtcore:uri="{}" adtcore:name="{}"/>"#,
            r#"</adtcore:objectReferences>"#
        ),
        xml::escape_xml_attr(&root),
        xml::escape_xml_attr(&obj_name),
    );

    let req = AdtRequest::post("/sap/bc/adt/activation")
        .with_param("method", "activate")
        .with_param("preauditRequested", "true")
        .with_header("Content-Type", "application/xml")
        .with_header("Accept", "application/xml")
        .with_body(body);

    let resp = ensure_success(t.request(req).await?)?;
    Ok(parse_activation_errors(&resp.body))
}

#[allow(clippy::too_many_arguments)]
pub async fn write_source(
    t: &dyn AdtTransport,
    policy: &SafetyPolicy,
    object_type: &str,
    name: &str,
    source: &str,
    package: Option<&str>,
    transport: Option<&str>,
    activate: bool,
    parent: Option<&str>,
    include: Option<&str>,
) -> Result<String> {
    // Validate target URI early before making any remote calls.
    let kind = uri::kind_code(object_type)?;
    let _ = resolve_write_source_path(object_type, name, parent, include)?;

    // 1. Resolve package from explicit parameter or existing object metadata.
    let pkg = match package.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => read::object_package(t, object_type, name, parent)
            .await?
            .ok_or_else(|| {
                AppError::Safety(format!(
                    "Cannot determine target package for '{}'; provide 'package' explicitly.",
                    name.trim()
                ))
            })?,
    };

    // 2. Enforce SafetyPolicy before syntax check, lock, or write.
    policy.check_write(&pkg, name, transport)?;

    // 3. Run syntax check with proposed source before locking.
    let check_msgs =
        read::syntax_check(t, object_type, name, Some(source), parent, "active").await?;
    let errors: Vec<String> = check_msgs
        .into_iter()
        .filter(|m| matches!(m.msg_type.as_str(), "E" | "A" | "X"))
        .map(|m| match m.line {
            Some(line) => format!("[{}] Line {}: {}", m.msg_type, line, m.text),
            None => format!("[{}] {}", m.msg_type, m.text),
        })
        .collect();
    if !errors.is_empty() {
        return Err(AppError::Validation(format!(
            "Syntax check failed; write aborted:\n{}",
            errors.join("\n")
        )));
    }

    // 4. Lock -> Put -> ALWAYS Unlock even if put_source fails.
    let lock_handle = lock_object(t, object_type, name, parent).await?;
    let put_res = put_source(
        t,
        object_type,
        name,
        source,
        &lock_handle,
        transport,
        parent,
        include,
    )
    .await;
    let unlocked = unlock_object(t, object_type, name, &lock_handle, parent).await;
    put_res?;

    let obj_upper = name.trim().to_ascii_uppercase();
    let pkg_upper = pkg.trim().to_ascii_uppercase();
    let unlock_suffix = if unlocked {
        ""
    } else {
        " (warning: unlock failed)"
    };

    // 5. Optionally activate.
    if activate {
        let act_errors = activate_object(t, object_type, name, parent).await?;
        if !act_errors.is_empty() {
            let formatted: Vec<String> = act_errors
                .into_iter()
                .map(|e| {
                    if e.line.is_empty() {
                        e.text
                    } else {
                        format!("Line {}: {}", e.line, e.text)
                    }
                })
                .collect();
            return Err(AppError::Validation(format!(
                "Source written for {kind} {obj_upper}{unlock_suffix}, but activation failed:\n{}",
                formatted.join("\n")
            )));
        }
        Ok(format!(
            "Successfully wrote, unlocked, and activated {kind} {obj_upper} (package {pkg_upper}){unlock_suffix}."
        ))
    } else {
        Ok(format!(
            "Successfully wrote and unlocked {kind} {obj_upper} (package {pkg_upper}, inactive){unlock_suffix}."
        ))
    }
}

fn resolve_write_source_path(
    object_type: &str,
    name: &str,
    parent: Option<&str>,
    include: Option<&str>,
) -> Result<String> {
    match include.map(str::trim).filter(|s| !s.is_empty()) {
        Some(inc) => {
            let kind = uri::kind_code(object_type)?;
            if kind != "CLAS" {
                return Err(AppError::Validation(format!(
                    "'include' parameter is only valid for CLAS objects, got '{kind}'"
                )));
            }
            uri::class_include_path(name, inc)
        }
        None => uri::source_path(object_type, name, parent),
    }
}

fn parse_activation_errors(xml_body: &str) -> Vec<ActivationError> {
    let mut errors = Vec::new();

    for attrs in xml::find_elements_attrs(xml_body, "checkMessage") {
        let msg_type = attrs
            .get("type")
            .cloned()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if matches!(msg_type.as_str(), "E" | "A" | "X") {
            let text = attrs
                .get("shortText")
                .or_else(|| attrs.get("text"))
                .cloned()
                .unwrap_or_default();
            let line = attrs.get("line").cloned().unwrap_or_default();
            errors.push(ActivationError { text, line });
        }
    }

    for (attrs, body) in xml::find_elements_with_body(xml_body, "msg") {
        let msg_type = attrs
            .get("type")
            .or_else(|| attrs.get("severity"))
            .cloned()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if matches!(msg_type.as_str(), "E" | "A" | "X") {
            let text = xml::extract_tag_text(&body, "txt")
                .or_else(|| xml::extract_tag_text(&body, "shortText"))
                .or_else(|| attrs.get("shortText").cloned())
                .unwrap_or_else(|| xml::unescape_xml(body.trim()));
            let line = attrs
                .get("line")
                .cloned()
                .or_else(|| xml::extract_tag_text(&body, "line"))
                .unwrap_or_default();
            errors.push(ActivationError { text, line });
        }
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{AdtResponse, SessionMode};
    use async_trait::async_trait;
    use std::sync::Mutex;

    struct MockAdtTransport {
        calls: Mutex<Vec<AdtRequest>>,
        fail_put: bool,
        fail_syntax: bool,
    }

    type CallRecord = (String, String, SessionMode, Vec<(String, String)>);

    impl MockAdtTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                fail_put: false,
                fail_syntax: false,
            }
        }

        fn call_summary(&self) -> Vec<CallRecord> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|r| {
                    (
                        r.method.clone(),
                        r.url.clone(),
                        r.session_mode,
                        r.params.clone(),
                    )
                })
                .collect()
        }
    }

    #[async_trait]
    impl AdtTransport for MockAdtTransport {
        async fn request(&self, req: AdtRequest) -> Result<AdtResponse> {
            let method = req.method.clone();
            let url = req.url.clone();
            let params = req.params.clone();
            self.calls.lock().unwrap().push(req);

            if method == "GET" && url == "/sap/bc/adt/programs/programs/ztest_prog" {
                return Ok(AdtResponse {
                    status: 200,
                    body: r#"<program:abapProgram><adtcore:packageRef adtcore:name="$TMP"/></program:abapProgram>"#.into(),
                    ..Default::default()
                });
            }

            if method == "POST" && url == "/sap/bc/adt/checkruns" {
                let body = if self.fail_syntax {
                    r#"<chkrun:checkReport><chkrun:checkMessage chkrun:type="E" chkrun:line="3" chkrun:shortText="Syntax error"/></chkrun:checkReport>"#
                } else {
                    r#"<chkrun:checkReport/>"#
                };
                return Ok(AdtResponse {
                    status: 200,
                    body: body.into(),
                    ..Default::default()
                });
            }

            if method == "POST" && params.iter().any(|(k, v)| k == "_action" && v == "LOCK") {
                return Ok(AdtResponse {
                    status: 200,
                    body: "<asx:abap><asx:values><DATA><LOCK_HANDLE>LH_999</LOCK_HANDLE></DATA></asx:values></asx:abap>".into(),
                    ..Default::default()
                });
            }

            if method == "PUT" {
                if self.fail_put {
                    return Ok(AdtResponse {
                        status: 500,
                        status_text: "Internal Server Error".into(),
                        body: "Write failed on SAP server".into(),
                        ..Default::default()
                    });
                }
                return Ok(AdtResponse {
                    status: 200,
                    ..Default::default()
                });
            }

            if method == "POST" && params.iter().any(|(k, v)| k == "_action" && v == "UNLOCK") {
                return Ok(AdtResponse {
                    status: 200,
                    ..Default::default()
                });
            }

            if method == "POST" && url == "/sap/bc/adt/activation" {
                return Ok(AdtResponse {
                    status: 200,
                    body: "<chkl:messages/>".into(),
                    ..Default::default()
                });
            }

            Ok(AdtResponse {
                status: 404,
                status_text: "Not Found".into(),
                ..Default::default()
            })
        }

        async fn close(&self) {}
    }

    fn permissive_policy() -> SafetyPolicy {
        SafetyPolicy {
            readonly: false,
            write_packages: vec!["Z*".into(), "Y*".into(), "$TMP".into()],
            require_transport: true,
        }
    }

    #[tokio::test]
    async fn write_source_executes_lock_put_unlock_activate_in_order() {
        let mock = MockAdtTransport::new();
        let policy = permissive_policy();

        let msg = write_source(
            &mock,
            &policy,
            "PROG",
            "ZTEST_PROG",
            "REPORT ztest_prog.",
            None,
            None,
            true,
            None,
            None,
        )
        .await
        .unwrap();

        assert!(msg.contains("activated"));
        let calls = mock.call_summary();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0].0, "GET"); // object_package
        assert_eq!(calls[1].1, "/sap/bc/adt/checkruns");
        assert_eq!(calls[2].0, "POST");
        assert_eq!(calls[2].2, SessionMode::Stateful); // LOCK
        assert!(calls[2].3.contains(&("_action".into(), "LOCK".into())));
        assert_eq!(calls[3].0, "PUT");
        assert_eq!(calls[3].2, SessionMode::Stateful); // PUT
        assert!(calls[3].3.contains(&("lockHandle".into(), "LH_999".into())));
        assert_eq!(calls[4].0, "POST");
        assert_eq!(calls[4].2, SessionMode::Stateful); // UNLOCK
        assert!(calls[4].3.contains(&("_action".into(), "UNLOCK".into())));
        assert!(calls[4].3.contains(&("lockHandle".into(), "LH_999".into())));
        assert_eq!(calls[5].1, "/sap/bc/adt/activation");
    }

    #[tokio::test]
    async fn write_source_always_unlocks_when_put_fails() {
        let mut mock = MockAdtTransport::new();
        mock.fail_put = true;
        let policy = permissive_policy();

        let res = write_source(
            &mock,
            &policy,
            "PROG",
            "ZTEST_PROG",
            "REPORT ztest_prog.",
            Some("$TMP"),
            None,
            true,
            None,
            None,
        )
        .await;

        assert!(res.is_err());
        let calls = mock.call_summary();
        assert_eq!(calls.len(), 4); // checkruns -> LOCK -> PUT -> UNLOCK (no activate)
        assert_eq!(calls[1].0, "POST");
        assert!(calls[1].3.contains(&("_action".into(), "LOCK".into())));
        assert_eq!(calls[2].0, "PUT");
        assert_eq!(calls[3].0, "POST");
        assert!(calls[3].3.contains(&("_action".into(), "UNLOCK".into())));
        assert!(calls[3].3.contains(&("lockHandle".into(), "LH_999".into())));
    }

    #[tokio::test]
    async fn safety_policy_rejects_before_any_lock_or_write() {
        let mock = MockAdtTransport::new();
        let mut policy = permissive_policy();
        policy.readonly = true;

        let err = write_source(
            &mock,
            &policy,
            "PROG",
            "ZTEST_PROG",
            "REPORT ztest_prog.",
            Some("$TMP"),
            None,
            true,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Safety(_)));
        assert!(mock.call_summary().is_empty());

        // Standard SAP object blocked before any network call when package is supplied
        let policy2 = permissive_policy();
        let err2 = write_source(
            &mock,
            &policy2,
            "CLAS",
            "CL_ABAP_TYPEDESCR",
            "CLASS cl_abap_typedescr DEFINITION.",
            Some("BASIS"),
            None,
            false,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err2, AppError::Safety(_)));
        assert!(mock.call_summary().is_empty());

        // Non-local package without transport blocked before syntax check / lock
        let err3 = write_source(
            &mock,
            &policy2,
            "PROG",
            "ZTEST_PROG",
            "REPORT ztest_prog.",
            Some("ZDEV"),
            None,
            false,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err3, AppError::Safety(_)));
        assert!(mock.call_summary().is_empty());
    }

    #[tokio::test]
    async fn syntax_error_aborts_before_lock() {
        let mut mock = MockAdtTransport::new();
        mock.fail_syntax = true;
        let policy = permissive_policy();

        let err = write_source(
            &mock,
            &policy,
            "PROG",
            "ZTEST_PROG",
            "INVALID ABAP.",
            Some("$TMP"),
            None,
            true,
            None,
            None,
        )
        .await
        .unwrap_err();

        assert!(matches!(err, AppError::Validation(_)));
        let calls = mock.call_summary();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, "/sap/bc/adt/checkruns");
    }
}
