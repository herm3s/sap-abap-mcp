use crate::error::{AppError, Result};
use regex::Regex;
use std::sync::OnceLock;

static ABAP_NAME_RE: OnceLock<Regex> = OnceLock::new();

/// Validates an ABAP object or package name against `^(?:/[A-Z0-9_]{1,8}/)?[A-Z0-9_$]{1,40}$`
/// (case-insensitive) to prevent path traversal and query injection.
pub fn is_valid_abap_name(name: &str) -> bool {
    let re = ABAP_NAME_RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:/[A-Z0-9_]{1,8}/)?[A-Z0-9_$]{1,40}$")
            .expect("ABAP name regex must compile")
    });
    re.is_match(name)
}

/// Maps an ADT object type or friendly alias to its canonical 4-character kind code.
pub fn kind_code(object_type: &str) -> Result<&'static str> {
    match object_type.trim().to_ascii_uppercase().as_str() {
        "PROG" | "PROGRAM" | "REPORT" | "PROG/P" => Ok("PROG"),
        "INCL" | "INCLUDE" | "PROG/I" => Ok("INCL"),
        "CLAS" | "CLASS" | "CLAS/OC" => Ok("CLAS"),
        "INTF" | "INTERFACE" | "INTF/OI" => Ok("INTF"),
        "FUGR" | "FUGR/F" | "FUNCTION_GROUP" | "FUNCTIONGROUP" => Ok("FUGR"),
        "FUNC" | "FUNCTION" | "FUGR/FF" | "FUNCTION_MODULE" => Ok("FUNC"),
        "DDLS" | "DDLS/DF" => Ok("DDLS"),
        "DDLX" | "DDLX/EX" => Ok("DDLX"),
        "BDEF" | "BDEF/BDO" => Ok("BDEF"),
        "SRVD" | "SRVD/SRV" => Ok("SRVD"),
        "DEVC" | "PACKAGE" | "DEVC/K" => Ok("DEVC"),
        other => Err(AppError::Validation(format!(
            "Unsupported ABAP object type: '{other}'"
        ))),
    }
}

fn validate_and_encode_segment(raw: &str, label: &str) -> Result<String> {
    let trimmed = raw.trim();
    if !is_valid_abap_name(trimmed) {
        return Err(AppError::Validation(format!(
            "Invalid ABAP {label} name: '{raw}'"
        )));
    }
    Ok(trimmed.to_ascii_lowercase().replace('/', "%2F"))
}

/// Returns the ADT root resource URI for an ABAP object.
pub fn root_path(object_type: &str, name: &str, parent: Option<&str>) -> Result<String> {
    let kind = kind_code(object_type)?;
    let encoded_name = validate_and_encode_segment(name, "object")?;

    match kind {
        "PROG" => Ok(format!("/sap/bc/adt/programs/programs/{encoded_name}")),
        "INCL" => Ok(format!("/sap/bc/adt/programs/includes/{encoded_name}")),
        "CLAS" => Ok(format!("/sap/bc/adt/oo/classes/{encoded_name}")),
        "INTF" => Ok(format!("/sap/bc/adt/oo/interfaces/{encoded_name}")),
        "FUGR" => Ok(format!("/sap/bc/adt/functions/groups/{encoded_name}")),
        "FUNC" => {
            let parent_raw = parent
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::Validation(
                        "Function module (FUNC) requires 'parent' (function group name)".into(),
                    )
                })?;
            let encoded_parent = validate_and_encode_segment(parent_raw, "function group")?;
            Ok(format!(
                "/sap/bc/adt/functions/groups/{encoded_parent}/fmodules/{encoded_name}"
            ))
        }
        "DDLS" => Ok(format!("/sap/bc/adt/ddic/ddl/sources/{encoded_name}")),
        "DDLX" => Ok(format!("/sap/bc/adt/ddic/ddlx/sources/{encoded_name}")),
        "BDEF" => Ok(format!("/sap/bc/adt/bo/behaviordefinitions/{encoded_name}")),
        "SRVD" => Ok(format!("/sap/bc/adt/ddic/srvd/sources/{encoded_name}")),
        "DEVC" => Ok(format!("/sap/bc/adt/packages/{encoded_name}")),
        _ => unreachable!("kind_code returns only known codes"),
    }
}

/// Returns the ADT main source URI for an ABAP object that carries source code.
pub fn source_path(object_type: &str, name: &str, parent: Option<&str>) -> Result<String> {
    let kind = kind_code(object_type)?;
    match kind {
        "FUGR" | "DEVC" => Err(AppError::Validation(format!(
            "Object type '{kind}' does not have direct source code"
        ))),
        _ => Ok(format!("{}/source/main", root_path(kind, name, parent)?)),
    }
}

/// Returns the ADT URI for a specific ABAP class include (`main`, `definitions`,
/// `implementations`, `macros`, or `testclasses`).
pub fn class_include_path(class_name: &str, include: &str) -> Result<String> {
    let root = root_path("CLAS", class_name, None)?;
    let inc = include.trim().to_ascii_lowercase();
    match inc.as_str() {
        "main" => Ok(format!("{root}/source/main")),
        "definitions" | "implementations" | "macros" | "testclasses" => {
            Ok(format!("{root}/includes/{inc}"))
        }
        _ => Err(AppError::Validation(format!(
            "Invalid class include '{include}': expected main, definitions, implementations, macros, or testclasses"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_aliases_to_kind_codes() {
        assert_eq!(kind_code("program").unwrap(), "PROG");
        assert_eq!(kind_code("REPORT").unwrap(), "PROG");
        assert_eq!(kind_code("PROG/P").unwrap(), "PROG");
        assert_eq!(kind_code("include").unwrap(), "INCL");
        assert_eq!(kind_code("PROG/I").unwrap(), "INCL");
        assert_eq!(kind_code("class").unwrap(), "CLAS");
        assert_eq!(kind_code("CLAS/OC").unwrap(), "CLAS");
        assert_eq!(kind_code("interface").unwrap(), "INTF");
        assert_eq!(kind_code("INTF/OI").unwrap(), "INTF");
        assert_eq!(kind_code("FUGR/F").unwrap(), "FUGR");
        assert_eq!(kind_code("function").unwrap(), "FUNC");
        assert_eq!(kind_code("FUGR/FF").unwrap(), "FUNC");
        assert_eq!(kind_code("DDLS/DF").unwrap(), "DDLS");
        assert_eq!(kind_code("DDLX/EX").unwrap(), "DDLX");
        assert_eq!(kind_code("BDEF/BDO").unwrap(), "BDEF");
        assert_eq!(kind_code("SRVD/SRV").unwrap(), "SRVD");
        assert_eq!(kind_code("package").unwrap(), "DEVC");
        assert_eq!(kind_code("DEVC/K").unwrap(), "DEVC");
        assert!(kind_code("UNKNOWN").is_err());
    }

    #[test]
    fn builds_root_and_source_paths() {
        assert_eq!(
            root_path("PROG", "ZTEST_REP", None).unwrap(),
            "/sap/bc/adt/programs/programs/ztest_rep"
        );
        assert_eq!(
            source_path("REPORT", "ZTEST_REP", None).unwrap(),
            "/sap/bc/adt/programs/programs/ztest_rep/source/main"
        );
        assert_eq!(
            source_path("DDLS/DF", "ZI_ORDER", None).unwrap(),
            "/sap/bc/adt/ddic/ddl/sources/zi_order/source/main"
        );
        assert_eq!(
            source_path("DDLX", "ZC_ORDER", None).unwrap(),
            "/sap/bc/adt/ddic/ddlx/sources/zc_order/source/main"
        );
        assert_eq!(
            source_path("BDEF", "ZR_ORDER", None).unwrap(),
            "/sap/bc/adt/bo/behaviordefinitions/zr_order/source/main"
        );
        assert_eq!(
            source_path("SRVD", "ZUI_ORDER", None).unwrap(),
            "/sap/bc/adt/ddic/srvd/sources/zui_order/source/main"
        );
        assert_eq!(
            root_path("DEVC", "$TMP", None).unwrap(),
            "/sap/bc/adt/packages/$tmp"
        );
        assert!(source_path("FUGR", "ZFG_TEST", None).is_err());
        assert!(source_path("DEVC", "$TMP", None).is_err());
    }

    #[test]
    fn func_requires_parent_and_builds_nested_uri() {
        assert!(root_path("FUNC", "Z_MY_FM", None).is_err());
        assert!(root_path("FUNC", "Z_MY_FM", Some("   ")).is_err());
        assert_eq!(
            root_path("FUNC", "Z_MY_FM", Some("ZFG_UTIL")).unwrap(),
            "/sap/bc/adt/functions/groups/zfg_util/fmodules/z_my_fm"
        );
        assert_eq!(
            source_path("FUGR/FF", "Z_MY_FM", Some("ZFG_UTIL")).unwrap(),
            "/sap/bc/adt/functions/groups/zfg_util/fmodules/z_my_fm/source/main"
        );
    }

    #[test]
    fn builds_class_include_paths() {
        assert_eq!(
            class_include_path("ZCL_DEMO", "main").unwrap(),
            "/sap/bc/adt/oo/classes/zcl_demo/source/main"
        );
        assert_eq!(
            class_include_path("ZCL_DEMO", "definitions").unwrap(),
            "/sap/bc/adt/oo/classes/zcl_demo/includes/definitions"
        );
        assert_eq!(
            class_include_path("ZCL_DEMO", "implementations").unwrap(),
            "/sap/bc/adt/oo/classes/zcl_demo/includes/implementations"
        );
        assert_eq!(
            class_include_path("ZCL_DEMO", "macros").unwrap(),
            "/sap/bc/adt/oo/classes/zcl_demo/includes/macros"
        );
        assert_eq!(
            class_include_path("ZCL_DEMO", "testclasses").unwrap(),
            "/sap/bc/adt/oo/classes/zcl_demo/includes/testclasses"
        );
        assert!(class_include_path("ZCL_DEMO", "invalid").is_err());
    }

    #[test]
    fn encodes_namespaced_objects_and_rejects_traversal() {
        assert!(is_valid_abap_name("/CUST/MY_PROG"));
        assert!(is_valid_abap_name("$TMP"));
        assert_eq!(
            root_path("PROG", "/CUST/MY_PROG", None).unwrap(),
            "/sap/bc/adt/programs/programs/%2Fcust%2Fmy_prog"
        );

        assert!(!is_valid_abap_name(""));
        assert!(!is_valid_abap_name("../etc/passwd"));
        assert!(!is_valid_abap_name("ZPROG?a=1"));
        assert!(!is_valid_abap_name("ZPROG#frag"));
        assert!(!is_valid_abap_name("ZPROG/SUB"));
        assert!(!is_valid_abap_name("/TOOLONGNS/ZPROG"));
        assert!(root_path("PROG", "../etc/passwd", None).is_err());
        assert!(root_path("FUNC", "Z_FM", Some("../bad")).is_err());
    }
}
