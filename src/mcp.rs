use crate::adt::atc::{
    format_atc_report, format_customizing, format_variants, get_customizing, get_worklist,
    list_variants, run_atc_check, run_atc_check_batch,
};
use crate::adt::enho::{read_enhancements, update_enhancement, EnhoUpdateParams};
use crate::adt::read::{
    get_inactive_objects, get_package_contents, get_source, get_where_used, read_adt_uri,
    run_sql_query_checked, search_objects, syntax_check,
};
use crate::adt::transport::{
    format_transport_detail, format_transport_list, get_transport, list_transports,
};
use crate::adt::write::{activate_object, write_source};
use crate::config::SapConfig;
use crate::error::{AppError, Result};
use crate::transport::AdtTransport;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true
    })
}

fn write_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": true
    })
}

/// Build the MCP `tools/list` definition array respecting `readonly` and opt-in flags.
pub fn list_tools_definitions(cfg: &SapConfig) -> Vec<Value> {
    let ro = read_only_annotations();
    let mut tools = vec![
        json!({
            "name": "SearchObject",
            "description": "Search for ABAP repository objects using ADT quickSearch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query / object name pattern (supports * wildcard, e.g. ZCL_*)."
                    },
                    "object_type": {
                        "type": "string",
                        "description": "Optional ADT object type filter (e.g. PROG, CLAS, INTF, FUGR, FUNC, DDLS, BDEF, DEVC)."
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum results to return (default: 50)."
                    }
                },
                "required": ["query"]
            },
            "annotations": ro
        }),
        json!({
            "name": "GetSource",
            "description": "Read ABAP source code of a program, include, class, interface, function module, CDS view (DDLS/DDLX), BDEF, or SRVD.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_type": {
                        "type": "string",
                        "description": "Object type: PROG, INCL, CLAS, INTF, FUNC, DDLS, DDLX, BDEF, SRVD."
                    },
                    "name": {
                        "type": "string",
                        "description": "ABAP object name."
                    },
                    "parent": {
                        "type": "string",
                        "description": "Parent function group name (required when object_type is FUNC)."
                    },
                    "include": {
                        "type": "string",
                        "description": "Class include (only for CLAS): main, definitions, implementations, macros, or testclasses."
                    }
                },
                "required": ["object_type", "name"]
            },
            "annotations": ro
        }),
        json!({
            "name": "GetWhereUsed",
            "description": "Find where-used references for an ABAP object.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_type": {
                        "type": "string",
                        "description": "Object type: PROG, INCL, CLAS, INTF, FUGR, FUNC, DDLS, DDLX, BDEF, SRVD, DEVC."
                    },
                    "name": {
                        "type": "string",
                        "description": "ABAP object name."
                    },
                    "parent": {
                        "type": "string",
                        "description": "Parent function group name (required when object_type is FUNC)."
                    }
                },
                "required": ["object_type", "name"]
            },
            "annotations": ro
        }),
        json!({
            "name": "GetPackageContents",
            "description": "List ABAP objects contained in a development package (DEVC).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "package_name": {
                        "type": "string",
                        "description": "ABAP package name (e.g. ZDEV, $TMP)."
                    },
                    "max_objects": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Maximum objects to return (default: 100)."
                    }
                },
                "required": ["package_name"]
            },
            "annotations": ro
        }),
        json!({
            "name": "ReadAdtUri",
            "description": "Read raw content from an explicit /sap/bc/adt/... URI (GET).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "uri": {
                        "type": "string",
                        "description": "ADT relative URI starting with /sap/bc/adt/."
                    },
                    "accept": {
                        "type": "string",
                        "description": "Optional HTTP Accept header (default: application/xml, text/plain)."
                    }
                },
                "required": ["uri"]
            },
            "annotations": ro
        }),
        json!({
            "name": "SyntaxCheck",
            "description": "Run an ABAP syntax check (abapCheckRun) on an object or proposed source code.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_type": {
                        "type": "string",
                        "description": "Object type: PROG, INCL, CLAS, INTF, FUNC, DDLS, DDLX, BDEF, SRVD."
                    },
                    "name": {
                        "type": "string",
                        "description": "ABAP object name."
                    },
                    "source": {
                        "type": "string",
                        "description": "Optional proposed source code to check instead of saved code."
                    },
                    "parent": {
                        "type": "string",
                        "description": "Parent function group name (required when object_type is FUNC)."
                    },
                    "version": {
                        "type": "string",
                        "description": "Object version: active (default) or inactive."
                    }
                },
                "required": ["object_type", "name"]
            },
            "annotations": ro
        }),
        json!({
            "name": "GetInactiveObjects",
            "description": "List inactive ABAP objects for the current user.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            },
            "annotations": ro
        }),
        json!({
            "name": "AtcGetCustomizing",
            "description": "Read SAP ATC customizing settings (default systemCheckVariant, ciCheckFlavour, and exemption reasons).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            },
            "annotations": ro
        }),
        json!({
            "name": "AtcListVariants",
            "description": "List available ATC / Code Inspector check variants on the SAP system (custom Z*/Y* listed first).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "description": "Case-insensitive substring filter on variant name or description."
                    },
                    "include_veri": {
                        "type": "boolean",
                        "description": "Include internal SAP VERI_* verification variants (default: false)."
                    }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "AtcRunCheck",
            "description": "Run an ATC check on an ABAP object (program, class, interface, function group, CDS, package, etc.) and return prioritized findings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_name": {
                        "type": "string",
                        "description": "ABAP object name (e.g. ZMY_PROGRAM or ZCL_MY_CLASS). Auto-resolved via quickSearch if object_type is omitted."
                    },
                    "object_type": {
                        "type": "string",
                        "description": "Optional object type: PROG, INCL, CLAS, INTF, FUGR, DDLS, BDEF, DEVC."
                    },
                    "object_uri": {
                        "type": "string",
                        "description": "Optional explicit ADT URI starting with /sap/bc/adt/ (overrides object_name/object_type)."
                    },
                    "check_variant": {
                        "type": "string",
                        "description": "ATC check variant (defaults to system customizing systemCheckVariant)."
                    },
                    "max_verdicts": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 2000,
                        "description": "Maximum findings to return (default: 200)."
                    },
                    "include_exempted": {
                        "type": "boolean",
                        "description": "Include exempted findings in the worklist (default: true)."
                    },
                    "include_code_snippets": {
                        "type": "boolean",
                        "description": "Fetch source lines and expand Syntax Check details (default: true)."
                    },
                    "include_doc_hints": {
                        "type": "boolean",
                        "description": "Fetch ATC finding documentation to show allowed #EC/## suppress hints or cannot-suppress warnings (default: true)."
                    }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "AtcGetWorklist",
            "description": "Retrieve findings from an existing ATC worklist ID on the SAP system.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "worklist_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Existing ATC worklist ID."
                    },
                    "include_exempted": {
                        "type": "boolean",
                        "description": "Include exempted findings (default: true)."
                    },
                    "include_code_snippets": {
                        "type": "boolean",
                        "description": "Fetch source lines and expand Syntax Check details (default: true)."
                    },
                    "include_doc_hints": {
                        "type": "boolean",
                        "description": "Fetch ATC finding documentation to show allowed #EC/## suppress hints or cannot-suppress warnings (default: true)."
                    }
                },
                "required": ["worklist_id"]
            },
            "annotations": ro
        }),
        json!({
            "name": "TransportList",
            "description": "List transport requests (E070/E07T) on SAP (read-only). Defaults to modifiable requests of the configured user.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "user": {
                        "type": "string",
                        "description": "SAP username (defaults to configured user; pass '*' for all users)."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["D", "R", "ALL"],
                        "description": "Transport status filter: D (Modifiable, default), R (Released), or ALL."
                    },
                    "category": {
                        "type": "string",
                        "enum": ["K", "W", "ALL"],
                        "description": "Transport type filter: K (Workbench), W (Customizing), or ALL (default)."
                    },
                    "filter": {
                        "type": "string",
                        "description": "Case-insensitive substring filter on transport number or description."
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum transport requests to return (default: 50)."
                    }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "TransportGet",
            "description": "Inspect a transport request or task (metadata, tasks, E071 objects, lock flags, and inactive object check).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "transport_number": {
                        "type": "string",
                        "minLength": 4,
                        "description": "Transport request or task number (e.g. DEVK900001 or DEVK900002)."
                    },
                    "include_inactive_check": {
                        "type": "boolean",
                        "description": "Cross-check objects against inactive objects list (default: true)."
                    }
                },
                "required": ["transport_number"]
            },
            "annotations": ro
        }),
        json!({
            "name": "AtcRunTransport",
            "description": "Run ATC across all ATC-checkable ABAP code objects inside a transport request or task (pre-release check).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "transport_number": {
                        "type": "string",
                        "minLength": 4,
                        "description": "Transport request or task number (e.g. DEVK900001)."
                    },
                    "check_variant": {
                        "type": "string",
                        "description": "ATC check variant (defaults to system customizing systemCheckVariant)."
                    },
                    "max_verdicts": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 2000,
                        "description": "Maximum findings to return (default: 500)."
                    },
                    "include_exempted": {
                        "type": "boolean",
                        "description": "Include exempted findings in the worklist (default: true)."
                    },
                    "include_code_snippets": {
                        "type": "boolean",
                        "description": "Fetch source lines and expand Syntax Check details (default: true)."
                    },
                    "include_doc_hints": {
                        "type": "boolean",
                        "description": "Fetch ATC finding documentation to show allowed #EC/## suppress hints or cannot-suppress warnings (default: true)."
                    }
                },
                "required": ["transport_number"]
            },
            "annotations": ro
        }),
        json!({
            "name": "EnhancementRead",
            "description": "Read/dump customer ENHO source-code hook implementations via optional SE24 helper classrun (default: ZCL_ENH_SOURCE_RUN). Requires the helper class to be manually created in SE24 ($TMP).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enho_name": {
                        "type": "string",
                        "description": "Optional ENHO name or substring filter. If omitted, returns a summary table of non-empty customer ENHO objects."
                    },
                    "runner_class": {
                        "type": "string",
                        "description": "Optional classrun helper class name (defaults to --enho-runner-class / ZCL_ENH_SOURCE_RUN)."
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum ENHO items to return (default: 50 summary, max 20 full dumps)."
                    }
                }
            },
            "annotations": ro
        }),
    ];

    if !cfg.disable_sql {
        tools.push(json!({
            "name": "RunSqlQuery",
            "description": "Execute a read-only Open SQL SELECT query via ADT freestyle datapreview (subject to --sql-allowed-tables / --sql-blocked-tables).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sql": {
                        "type": "string",
                        "description": "Read-only Open SQL SELECT query (no semicolons or mutating keywords)."
                    },
                    "row_number": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 1000,
                        "description": "Maximum rows to return (default: 100)."
                    }
                },
                "required": ["sql"]
            },
            "annotations": ro
        }));
    }

    if !cfg.readonly {
        let wr = write_annotations();
        tools.push(json!({
            "name": "WriteSource",
            "description": "Safely write ABAP source code (enforces SafetyPolicy, runs syntax check, locks, updates, always unlocks, and optionally activates).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_type": {
                        "type": "string",
                        "description": "Object type: PROG, INCL, CLAS, INTF, FUNC, DDLS, DDLX, BDEF, SRVD."
                    },
                    "name": {
                        "type": "string",
                        "description": "ABAP object name (customer namespace Z*, Y*, or /.../)."
                    },
                    "source": {
                        "type": "string",
                        "description": "Full ABAP source code to write."
                    },
                    "package": {
                        "type": "string",
                        "description": "Target package (auto-resolved from existing object if omitted)."
                    },
                    "transport": {
                        "type": "string",
                        "description": "Transport request number (required for non-local packages when --require-transport is enabled)."
                    },
                    "activate": {
                        "type": "boolean",
                        "description": "Activate object after writing (default: true)."
                    },
                    "parent": {
                        "type": "string",
                        "description": "Parent function group name (required when object_type is FUNC)."
                    },
                    "include": {
                        "type": "string",
                        "description": "Class include (only for CLAS): main, definitions, implementations, macros, or testclasses."
                    }
                },
                "required": ["object_type", "name", "source"]
            },
            "annotations": wr
        }));
        tools.push(json!({
            "name": "ActivateObject",
            "description": "Activate an inactive ABAP object.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_type": {
                        "type": "string",
                        "description": "Object type: PROG, INCL, CLAS, INTF, FUGR, FUNC, DDLS, DDLX, BDEF, SRVD."
                    },
                    "name": {
                        "type": "string",
                        "description": "ABAP object name (customer namespace Z*, Y*, or /.../)."
                    },
                    "parent": {
                        "type": "string",
                        "description": "Parent function group name (required when object_type is FUNC)."
                    }
                },
                "required": ["object_type", "name"]
            },
            "annotations": wr
        }));
    }

    if cfg.enho_write_enabled() {
        let wr = write_annotations();
        tools.push(json!({
            "name": "EnhancementUpdate",
            "description": "DEV-ONLY opt-in tool (requires --enable-enho-write and SE24 $TMP helper ZCL_ENH_SOURCE_RUN). Updates an existing ENHO hook implementation source safely with dry_run=true default, SafetyPolicy checks, Transport enforcement, and automatic helper restore.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enho_name": {
                        "type": "string",
                        "description": "Customer ENHO enhancement implementation name (Z*, Y*, or /.../)."
                    },
                    "full_name": {
                        "type": "string",
                        "description": "Exact hook FULL_NAME position (copied from EnhancementRead output)."
                    },
                    "source": {
                        "type": "string",
                        "description": "Replacement ABAP source code for the hook implementation."
                    },
                    "package": {
                        "type": "string",
                        "description": "Optional ENHO package name (auto-resolved from TADIR if omitted)."
                    },
                    "transport": {
                        "type": "string",
                        "description": "Workbench transport request number (required for non-local packages)."
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "Validate lock/package/hook position without saving changes (default: true)."
                    },
                    "activate": {
                        "type": "boolean",
                        "description": "Activate the ENHO after saving when dry_run=false (default: true)."
                    },
                    "runner_class": {
                        "type": "string",
                        "description": "Optional SE24 $TMP helper class name (defaults to --enho-runner-class / ZCL_ENH_SOURCE_RUN)."
                    }
                },
                "required": ["enho_name", "full_name", "source"]
            },
            "annotations": wr
        }));
    }

    tools
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation(format!("Missing required parameter '{key}'")))
}

fn opt_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn opt_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn esc_md(s: &str) -> String {
    s.replace('|', "\\|")
        .replace("\r\n", " ")
        .replace('\n', " ")
}

fn format_sql_rows(rows: &[HashMap<String, String>]) -> String {
    if rows.is_empty() {
        return "Query returned 0 rows.".to_string();
    }
    let mut cols_set = BTreeSet::new();
    for r in rows {
        for k in r.keys() {
            cols_set.insert(k.clone());
        }
    }
    let cols: Vec<String> = cols_set.into_iter().collect();
    let mut lines = Vec::with_capacity(rows.len() + 3);
    lines.push(format!("Query returned {} row(s):", rows.len()));
    lines.push(String::new());
    lines.push(format!("| {} |", cols.join(" | ")));
    lines.push(format!("|{}|", vec!["---"; cols.len()].join("|")));
    for r in rows {
        let cells: Vec<String> = cols
            .iter()
            .map(|c| esc_md(r.get(c).map(String::as_str).unwrap_or("")))
            .collect();
        lines.push(format!("| {} |", cells.join(" | ")));
    }
    lines.join("\n")
}

async fn execute_tool(
    name: &str,
    args: &Value,
    t: &dyn AdtTransport,
    cfg: &SapConfig,
) -> Result<String> {
    match name {
        "SearchObject" => {
            let query = req_str(args, "query")?;
            let object_type = opt_str(args, "object_type");
            let max_results = opt_usize(args, "max_results", 50).clamp(1, 200);
            let hits = search_objects(t, query, object_type, max_results).await?;
            if hits.is_empty() {
                return Ok(format!("No ABAP objects found matching '{query}'."));
            }
            let mut lines = vec![
                format!("## Search Results ({} found)", hits.len()),
                String::new(),
                "| Type | Name | Package | URI | Description |".to_string(),
                "|---|---|---|---|---|".to_string(),
            ];
            for h in hits {
                lines.push(format!(
                    "| {} | `{}` | {} | `{}` | {} |",
                    esc_md(&h.adt_type),
                    esc_md(&h.name),
                    esc_md(&h.package_name),
                    esc_md(&h.uri),
                    esc_md(&h.description),
                ));
            }
            Ok(lines.join("\n"))
        }
        "GetSource" => {
            let object_type = req_str(args, "object_type")?;
            let obj_name = req_str(args, "name")?;
            let parent = opt_str(args, "parent");
            let include = opt_str(args, "include");
            get_source(t, object_type, obj_name, parent, include).await
        }
        "GetWhereUsed" => {
            let object_type = req_str(args, "object_type")?;
            let obj_name = req_str(args, "name")?;
            let parent = opt_str(args, "parent");
            get_where_used(t, object_type, obj_name, parent).await
        }
        "GetPackageContents" => {
            let package_name = req_str(args, "package_name")?;
            let max_objects = opt_usize(args, "max_objects", 100).clamp(1, 500);
            get_package_contents(t, package_name, max_objects).await
        }
        "RunSqlQuery" => {
            let sql = req_str(args, "sql")?;
            let row_number = opt_usize(args, "row_number", 100).clamp(1, 1000);
            let rows = run_sql_query_checked(t, &cfg.sql_policy(), sql, row_number).await?;
            Ok(format_sql_rows(&rows))
        }
        "ReadAdtUri" => {
            let uri = req_str(args, "uri")?;
            let accept = opt_str(args, "accept");
            read_adt_uri(t, uri, accept).await
        }
        "SyntaxCheck" => {
            let object_type = req_str(args, "object_type")?;
            let obj_name = req_str(args, "name")?;
            let source = args.get("source").and_then(|v| v.as_str());
            let parent = opt_str(args, "parent");
            let version = opt_str(args, "version").unwrap_or("active");
            let msgs = syntax_check(t, object_type, obj_name, source, parent, version).await?;
            if msgs.is_empty() {
                return Ok("Syntax check passed with no messages.".to_string());
            }
            let lines: Vec<String> = msgs
                .into_iter()
                .map(|m| match m.line {
                    Some(line) => format!("- [{}] Line {}: {}", m.msg_type, line, m.text),
                    None => format!("- [{}] {}", m.msg_type, m.text),
                })
                .collect();
            Ok(format!(
                "Syntax check messages ({}):\n{}",
                lines.len(),
                lines.join("\n")
            ))
        }
        "GetInactiveObjects" => {
            let items = get_inactive_objects(t).await?;
            if items.is_empty() {
                return Ok("No inactive objects found.".to_string());
            }
            let mut lines = vec![
                format!("## Inactive Objects ({})", items.len()),
                String::new(),
                "| Type | Name | URI |".to_string(),
                "|---|---|---|".to_string(),
            ];
            for item in items {
                lines.push(format!(
                    "| {} | `{}` | `{}` |",
                    esc_md(&item.adt_type),
                    esc_md(&item.name),
                    esc_md(&item.uri),
                ));
            }
            Ok(lines.join("\n"))
        }
        "AtcGetCustomizing" => {
            let cust = get_customizing(t).await?;
            Ok(format_customizing(&cust))
        }
        "AtcListVariants" => {
            let filter = opt_str(args, "filter").unwrap_or("");
            let include_veri = opt_bool(args, "include_veri", false);
            let res = list_variants(t, filter, include_veri).await?;
            Ok(format_variants(&res))
        }
        "AtcRunCheck" => {
            let object_name = opt_str(args, "object_name");
            let object_type = opt_str(args, "object_type");
            let object_uri = opt_str(args, "object_uri");
            let check_variant = opt_str(args, "check_variant");
            let max_verdicts = opt_usize(args, "max_verdicts", 200);
            let include_exempted = opt_bool(args, "include_exempted", true);
            let include_code_snippets = opt_bool(args, "include_code_snippets", true);
            let include_doc_hints = opt_bool(args, "include_doc_hints", true);
            let res = run_atc_check(
                t,
                object_name,
                object_type,
                object_uri,
                check_variant,
                max_verdicts,
                include_exempted,
                include_code_snippets,
                include_doc_hints,
            )
            .await?;
            Ok(format_atc_report(&res))
        }
        "AtcGetWorklist" => {
            let worklist_id = req_str(args, "worklist_id")?;
            let include_exempted = opt_bool(args, "include_exempted", true);
            let include_code_snippets = opt_bool(args, "include_code_snippets", true);
            let include_doc_hints = opt_bool(args, "include_doc_hints", true);
            let res = get_worklist(
                t,
                worklist_id,
                include_exempted,
                include_code_snippets,
                include_doc_hints,
            )
            .await?;
            Ok(format_atc_report(&res))
        }
        "TransportList" => {
            let user = opt_str(args, "user");
            let status = opt_str(args, "status").unwrap_or("D");
            let category = opt_str(args, "category").unwrap_or("ALL");
            let filter = opt_str(args, "filter").unwrap_or("");
            let max_results = opt_usize(args, "max_results", 50);
            let res = list_transports(
                t,
                &cfg.username,
                user,
                status,
                category,
                filter,
                max_results,
            )
            .await?;
            Ok(format_transport_list(&res))
        }
        "TransportGet" => {
            let transport_number = req_str(args, "transport_number")?;
            let include_inactive_check = opt_bool(args, "include_inactive_check", true);
            let res = get_transport(t, transport_number, include_inactive_check).await?;
            Ok(format_transport_detail(&res))
        }
        "AtcRunTransport" => {
            let transport_number = req_str(args, "transport_number")?;
            let check_variant = opt_str(args, "check_variant");
            let max_verdicts = opt_usize(args, "max_verdicts", 500);
            let include_exempted = opt_bool(args, "include_exempted", true);
            let include_code_snippets = opt_bool(args, "include_code_snippets", true);
            let include_doc_hints = opt_bool(args, "include_doc_hints", true);

            let tr = get_transport(t, transport_number, true).await?;
            if tr.atc_targets.is_empty() {
                let desc = if tr.header.description.is_empty() {
                    "(none)"
                } else {
                    &tr.header.description
                };
                let inactive_line = if tr.inactive_in_transport.is_empty() {
                    "- **Inactive Objects:** None".to_string()
                } else {
                    format!(
                        "- **WARNING — Inactive Objects:** {}",
                        tr.inactive_in_transport.join(", ")
                    )
                };
                return Ok([
                    format!("## ATC Transport Check: {}", tr.header.number),
                    format!("- **Description:** {desc}"),
                    format!(
                        "- **Objects in TR:** {} total, **0 ATC-checkable ABAP code objects** (e.g. customizing/DDIC/non-code entries only).",
                        tr.objects.len()
                    ),
                    inactive_line,
                ]
                .join("\n"));
            }

            let desc = if tr.header.description.is_empty() {
                "(none)"
            } else {
                &tr.header.description
            };
            let owner = if tr.header.owner.is_empty() {
                "-"
            } else {
                &tr.header.owner
            };
            let target = if tr.header.target.is_empty() {
                "-"
            } else {
                &tr.header.target
            };
            let tasks_str = if tr.tasks.is_empty() {
                "(none)".to_string()
            } else {
                tr.tasks
                    .iter()
                    .map(|task| format!("`{}`", task.number))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let checked_str = tr
                .atc_targets
                .iter()
                .map(|tgt| format!("`{}` ({})", tgt.name, tgt.object_type))
                .collect::<Vec<_>>()
                .join(", ");

            let mut subtitle_lines = vec![
                format!("- **Description:** {desc}"),
                format!("- **Owner / Target:** {owner} / {target}"),
                format!("- **Tasks:** {tasks_str}"),
                format!(
                    "- **Checked Objects ({}):** {checked_str}",
                    tr.atc_targets.len()
                ),
                format!(
                    "- **Skipped Non-Code / DDIC Entries:** {}",
                    tr.skipped_objects.len()
                ),
            ];
            if !tr.inactive_in_transport.is_empty() {
                let joined = tr
                    .inactive_in_transport
                    .iter()
                    .map(|x| format!("`{x}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                subtitle_lines.push(format!(
                    "- **WARNING — Inactive Objects Detected:** {joined}"
                ));
            }

            let result = run_atc_check_batch(
                t,
                tr.atc_targets,
                check_variant,
                max_verdicts,
                include_exempted,
                include_code_snippets,
                include_doc_hints,
                &format!("ATC Transport Check: {}", tr.header.number),
                subtitle_lines,
            )
            .await?;
            Ok(format_atc_report(&result))
        }
        "WriteSource" => {
            if cfg.readonly {
                return Err(AppError::Safety(
                    "Server is running in --readonly mode; WriteSource is disabled.".into(),
                ));
            }
            let object_type = req_str(args, "object_type")?;
            let obj_name = req_str(args, "name")?;
            let source = args.get("source").and_then(|v| v.as_str()).ok_or_else(|| {
                AppError::Validation("Missing required parameter 'source'".into())
            })?;
            let package = opt_str(args, "package");
            let transport = opt_str(args, "transport");
            let activate = opt_bool(args, "activate", true);
            let parent = opt_str(args, "parent");
            let include = opt_str(args, "include");
            let policy = cfg.safety_policy();
            write_source(
                t,
                &policy,
                object_type,
                obj_name,
                source,
                package,
                transport,
                activate,
                parent,
                include,
            )
            .await
        }
        "ActivateObject" => {
            if cfg.readonly {
                return Err(AppError::Safety(
                    "Server is running in --readonly mode; ActivateObject is disabled.".into(),
                ));
            }
            let object_type = req_str(args, "object_type")?;
            let obj_name = req_str(args, "name")?;
            let upper = obj_name.to_ascii_uppercase();
            if !(upper.starts_with('Z') || upper.starts_with('Y') || upper.starts_with('/')) {
                return Err(AppError::Safety(format!(
                    "Refusing to activate standard SAP object '{upper}'. Only customer namespace (Z*, Y*, /.../) is permitted."
                )));
            }
            let parent = opt_str(args, "parent");
            let errors = activate_object(t, object_type, obj_name, parent).await?;
            if errors.is_empty() {
                Ok(format!(
                    "Successfully activated {} {}.",
                    object_type.trim().to_ascii_uppercase(),
                    upper
                ))
            } else {
                let formatted: Vec<String> = errors
                    .into_iter()
                    .map(|e| {
                        if e.line.is_empty() {
                            e.text
                        } else {
                            format!("Line {}: {}", e.line, e.text)
                        }
                    })
                    .collect();
                Err(AppError::Validation(format!(
                    "Activation failed for {upper}:\n{}",
                    formatted.join("\n")
                )))
            }
        }
        "EnhancementRead" => {
            let enho_name = opt_str(args, "enho_name");
            let runner = opt_str(args, "runner_class")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&cfg.enho_runner_class);
            let max_results = opt_usize(args, "max_results", 50);
            read_enhancements(t, runner, enho_name, max_results).await
        }
        "EnhancementUpdate" => {
            let enho_name = req_str(args, "enho_name")?;
            let full_name = req_str(args, "full_name")?;
            let source = args.get("source").and_then(|v| v.as_str()).ok_or_else(|| {
                AppError::Validation("Missing required parameter 'source'".into())
            })?;
            let package = opt_str(args, "package");
            let transport = opt_str(args, "transport");
            let dry_run = opt_bool(args, "dry_run", true);
            let activate = opt_bool(args, "activate", true);
            let runner_class = opt_str(args, "runner_class");
            update_enhancement(
                t,
                cfg,
                EnhoUpdateParams {
                    enho_name,
                    full_name,
                    source,
                    package,
                    transport,
                    dry_run,
                    activate,
                    runner_class,
                },
            )
            .await
        }
        other => Err(AppError::Validation(format!("Unknown tool: '{other}'"))),
    }
}

/// Process a single JSON-RPC 2.0 request line, returning `Some(response_json)` for requests
/// or `None` for notifications.
pub async fn handle_json_rpc_line(
    line: &str,
    transport: &dyn AdtTransport,
    config: &SapConfig,
) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
        Ok(r) => r,
        Err(e) => {
            let resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
            return serde_json::to_string(&resp).ok();
        }
    };

    // JSON-RPC 2.0 notifications have no `id` field and must not produce a response.
    let id = req.id?;

    let response = match req.method.as_str() {
        "initialize" => JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "sap-abap-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(
            id,
            json!({
                "tools": list_tools_definitions(config)
            }),
        ),
        "tools/call" => {
            let params = req.params.unwrap_or(Value::Null);
            let tool_name = params.get("name").and_then(|v| v.as_str());
            match tool_name {
                None => JsonRpcResponse::err(id, -32602, "Invalid params: missing tool 'name'"),
                Some(name) => {
                    let args = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let call_result = match execute_tool(name, &args, transport, config).await {
                        Ok(text) => json!({
                            "content": [{ "type": "text", "text": text }]
                        }),
                        Err(e) => json!({
                            "content": [{ "type": "text", "text": format!("Error: {e}") }],
                            "isError": true
                        }),
                    };
                    JsonRpcResponse::ok(id, call_result)
                }
            }
        }
        other => JsonRpcResponse::err(id, -32601, format!("Method not found: {other}")),
    };

    serde_json::to_string(&response).ok()
}

/// Run the MCP stdio JSON-RPC 2.0 server over arbitrary async streams (testable).
pub async fn serve_io<R, W>(
    reader: R,
    mut writer: W,
    transport: Arc<dyn AdtTransport>,
    config: Arc<SapConfig>,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = reader.lines();
    while let Some(line) = lines.next_line().await? {
        if let Some(resp_json) = handle_json_rpc_line(&line, transport.as_ref(), &config).await {
            writer.write_all(resp_json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Run the MCP stdio JSON-RPC 2.0 server on `tokio::io::stdin()` / `tokio::io::stdout()`.
pub async fn serve_stdio(transport: Arc<dyn AdtTransport>, config: Arc<SapConfig>) -> Result<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    serve_io(stdin, stdout, transport, config).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConnectionType;
    use crate::transport::{AdtRequest, AdtResponse};
    use async_trait::async_trait;

    struct StubTransport {
        fail_requests: bool,
    }

    #[async_trait]
    impl AdtTransport for StubTransport {
        async fn request(&self, _req: AdtRequest) -> Result<AdtResponse> {
            if self.fail_requests {
                return Err(AppError::Http {
                    status: 500,
                    message: "SAP backend unavailable".to_string(),
                });
            }
            Ok(AdtResponse {
                status: 200,
                status_text: "OK".to_string(),
                headers: HashMap::new(),
                body: String::new(),
            })
        }

        async fn close(&self) {}
    }

    fn test_config(readonly: bool) -> SapConfig {
        SapConfig {
            url: "https://sap.example.com:443".to_string(),
            client: "100".to_string(),
            username: "DEVUSER".to_string(),
            password: "secret".to_string(),
            language: "EN".to_string(),
            connection_type: ConnectionType::Http,
            sysnr: "00".to_string(),
            readonly,
            write_packages: vec!["Z*".into(), "Y*".into(), "$TMP".into()],
            require_transport: true,
            insecure: false,
            timeout_secs: 30,
            enho_runner_class: "ZCL_ENH_SOURCE_RUN".to_string(),
            enable_enho_write: false,
            disable_sql: false,
            sql_allowed_tables: vec![],
            sql_blocked_tables: vec![],
        }
    }

    #[tokio::test]
    async fn initialize_and_notifications_behave_per_mcp_spec() {
        let transport = StubTransport {
            fail_requests: false,
        };
        let cfg = test_config(true);

        let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#;
        let resp_str = handle_json_rpc_line(init_req, &transport, &cfg)
            .await
            .expect("initialize must respond");
        let resp: Value = serde_json::from_str(&resp_str).unwrap();
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(resp["result"]["serverInfo"]["name"], "sap-abap-mcp");
        assert!(resp["result"]["capabilities"]["tools"].is_object());

        // Notification must produce no response
        let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(handle_json_rpc_line(notif, &transport, &cfg)
            .await
            .is_none());

        // Ping must respond with empty object
        let ping = r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#;
        let ping_resp: Value =
            serde_json::from_str(&handle_json_rpc_line(ping, &transport, &cfg).await.unwrap())
                .unwrap();
        assert_eq!(ping_resp["id"], "p1");
        assert_eq!(ping_resp["result"], json!({}));
    }

    #[tokio::test]
    async fn tools_list_respects_readonly_flag() {
        let transport = StubTransport {
            fail_requests: false,
        };
        let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;

        let ro_cfg = test_config(true);
        let ro_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(list_req, &transport, &ro_cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        let ro_names: Vec<&str> = ro_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(ro_names.len(), 16);
        assert!(!ro_names.contains(&"WriteSource"));
        assert!(!ro_names.contains(&"ActivateObject"));
        assert!(!ro_names.contains(&"EnhancementUpdate"));
        assert!(ro_names.contains(&"SearchObject"));
        assert!(ro_names.contains(&"AtcRunTransport"));
        assert!(ro_names.contains(&"EnhancementRead"));

        let rw_cfg = test_config(false);
        let rw_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(list_req, &transport, &rw_cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        let rw_names: Vec<&str> = rw_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(rw_names.len(), 18);
        assert!(rw_names.contains(&"WriteSource"));
        assert!(rw_names.contains(&"ActivateObject"));
        assert!(rw_names.contains(&"EnhancementRead"));
        assert!(!rw_names.contains(&"EnhancementUpdate"));

        let mut enho_rw_cfg = test_config(false);
        enho_rw_cfg.enable_enho_write = true;
        enho_rw_cfg.disable_sql = true;
        let enho_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(list_req, &transport, &enho_rw_cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        let enho_names: Vec<&str> = enho_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(enho_names.len(), 18);
        assert!(enho_names.contains(&"EnhancementUpdate"));
        assert!(!enho_names.contains(&"RunSqlQuery"));
    }

    #[tokio::test]
    async fn tools_call_returns_is_error_without_terminating_server() {
        let transport = StubTransport {
            fail_requests: true,
        };
        let cfg = test_config(true);

        // Backend error returns isError: true
        let call_req = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"AtcGetCustomizing","arguments":{}}}"#;
        let resp: Value = serde_json::from_str(
            &handle_json_rpc_line(call_req, &transport, &cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(resp["id"], 3);
        assert_eq!(resp["result"]["isError"], true);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Error:"));
        assert!(text.contains("SAP backend unavailable"));

        // WriteSource in readonly mode returns isError: true
        let write_req = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"WriteSource","arguments":{"object_type":"PROG","name":"ZTEST","source":"REPORT ztest."}}}"#;
        let write_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(write_req, &transport, &cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(write_resp["result"]["isError"], true);
        assert!(write_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("--readonly"));

        // EnhancementUpdate without --enable-enho-write returns isError: true
        let rw_cfg = test_config(false);
        let enho_req = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"EnhancementUpdate","arguments":{"enho_name":"ZMY_ENH","full_name":"\\TY:CL\\ME:M\\SE:BEGIN\\EI","source":"DATA lv_x TYPE i."}}}"#;
        let enho_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(enho_req, &transport, &rw_cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(enho_resp["result"]["isError"], true);
        assert!(enho_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("--enable-enho-write"));

        // RunSqlQuery when --disable-sql is set returns isError: true
        let mut no_sql_cfg = test_config(true);
        no_sql_cfg.disable_sql = true;
        let sql_req = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"RunSqlQuery","arguments":{"sql":"SELECT * FROM T000"}}}"#;
        let sql_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(sql_req, &transport, &no_sql_cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sql_resp["result"]["isError"], true);
        assert!(sql_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("--disable-sql"));

        // Unknown tool returns isError: true
        let unknown_req = r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"DoesNotExist","arguments":{}}}"#;
        let unknown_resp: Value = serde_json::from_str(
            &handle_json_rpc_line(unknown_req, &transport, &cfg)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(unknown_resp["result"]["isError"], true);
    }
}
