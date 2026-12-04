use crate::adt::{read, uri, write, xml};
use crate::config::{SafetyPolicy, SapConfig};
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtTransport};
use regex::Regex;
use std::sync::OnceLock;

pub const DISPATCH_START: &str = "*>>MCP_DISPATCH_START";
pub const DISPATCH_END: &str = "*<<MCP_DISPATCH_END";

static TR_RE: OnceLock<Regex> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnhoHookImpl {
    pub position: String,
    pub extid: Option<String>,
    pub source_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnhoEntry {
    pub name: String,
    pub package: String,
    pub object_info: String,
    pub hooks: Vec<EnhoHookImpl>,
}

#[derive(Debug, Clone)]
pub struct EnhoUpdateParams<'a> {
    pub enho_name: &'a str,
    pub full_name: &'a str,
    pub source: &'a str,
    pub package: Option<&'a str>,
    pub transport: Option<&'a str>,
    pub dry_run: bool,
    pub activate: bool,
    pub runner_class: Option<&'a str>,
}

fn validate_runner_class(raw: &str) -> Result<String> {
    let upper = raw.trim().to_ascii_uppercase();
    if !uri::is_valid_abap_name(&upper)
        || !(upper.starts_with('Z') || upper.starts_with('Y') || upper.starts_with('/'))
    {
        return Err(AppError::Validation(format!(
            "Invalid ENHO helper class name '{raw}'. Must be a customer class (Z*, Y*, or /.../)."
        )));
    }
    Ok(upper)
}

fn validate_enho_name(raw: &str) -> Result<String> {
    let upper = raw.trim().to_ascii_uppercase();
    if !uri::is_valid_abap_name(&upper) {
        return Err(AppError::Validation(format!("Invalid ENHO name '{raw}'.")));
    }
    Ok(upper)
}

fn validate_transport_opt(raw: Option<&str>) -> Result<Option<String>> {
    let Some(tr) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let upper = tr.to_ascii_uppercase();
    let re = TR_RE.get_or_init(|| Regex::new(r"^[A-Z0-9]{4,20}$").unwrap());
    if !re.is_match(&upper) {
        return Err(AppError::Validation(format!(
            "Invalid transport request number '{tr}'."
        )));
    }
    Ok(Some(upper))
}

fn is_not_found_error(err: &AppError) -> bool {
    match err {
        AppError::Http { status, message } => {
            *status == 404
                || message.to_ascii_lowercase().contains("not found")
                || message.to_ascii_lowercase().contains("does not exist")
        }
        AppError::Rfc(msg) => msg.contains("404") || msg.to_ascii_lowercase().contains("not found"),
        _ => false,
    }
}

fn se24_setup_error(runner_class: &str, detail: &str) -> AppError {
    AppError::Config(format!(
        "Helper class {runner_class} is not installed or could not be executed ({detail}). \
         This optional feature requires creating {runner_class} manually in SAP SE24 \
         (package $TMP, Source Code-Based mode) from `abap/ZCL_ENH_SOURCE_RUN.abap`."
    ))
}

fn classrun_uri(runner_class: &str) -> Result<String> {
    let clean = validate_runner_class(runner_class)?;
    let encoded = clean.replace('/', "%2F");
    Ok(format!("/sap/bc/adt/oo/classrun/{encoded}"))
}

/// Normalize ADT `classrun` output lines.
///
/// SAP `IF_OO_ADT_CLASSRUN` outputs `\r\n` and separates individual `write_text` calls
/// with a blank spacer line (`line1\n\nline2`). When virtually every non-empty line is
/// separated by blank spacer lines, collapse one spacer per gap so ABAP source lines
/// remain readable without losing intentional extra blank lines.
/// Returns true when every `&` in `raw` starts a well-formed XML entity, i.e. the
/// output was HTML/XML-escaped by SAP (as `IF_OO_ADT_CLASSRUN` does on 7.50:
/// `*&---` arrives as `*&amp;---`). Unescaped output (a bare `&`) is left untouched
/// so literal `&lt;` text in ABAP source is never decoded by mistake.
fn looks_xml_escaped(raw: &str) -> bool {
    static ENTITY_RE: OnceLock<Regex> = OnceLock::new();
    let re = ENTITY_RE.get_or_init(|| {
        Regex::new(r"^&(?:amp|lt|gt|quot|apos|nbsp|ndash|mdash|#\d+|#[xX][0-9a-fA-F]+);")
            .expect("entity regex must compile")
    });
    let mut saw_entity = false;
    for (idx, _) in raw.match_indices('&') {
        if !re.is_match(&raw[idx..]) {
            return false;
        }
        saw_entity = true;
    }
    saw_entity
}

fn normalize_classrun_lines(raw: &str) -> Vec<String> {
    let decoded;
    let raw = if looks_xml_escaped(raw) {
        decoded = xml::unescape_xml(raw);
        decoded.as_str()
    } else {
        raw
    };
    let normalized = raw.replace("\r\n", "\n");
    let lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
    if lines.len() < 4 {
        return lines;
    }

    let mut non_empty = 0usize;
    let mut separated_by_blank = 0usize;
    for i in 0..lines.len().saturating_sub(2) {
        if !lines[i].is_empty() && lines[i + 1].is_empty() && !lines[i + 2].is_empty() {
            separated_by_blank += 1;
        }
        if !lines[i].is_empty() {
            non_empty += 1;
        }
    }

    // Heuristic: if >= 60% of adjacent non-empty lines have a single empty spacer between them,
    // treat single empty lines as ADT `write_text` separators.
    if non_empty >= 3 && separated_by_blank * 5 >= non_empty * 3 {
        let mut collapsed = Vec::with_capacity(lines.len());
        let mut i = 0;
        while i < lines.len() {
            if lines[i].is_empty()
                && i > 0
                && !lines[i - 1].is_empty()
                && i + 1 < lines.len()
                && !lines[i + 1].is_empty()
            {
                i += 1;
                continue;
            }
            collapsed.push(lines[i].clone());
            i += 1;
        }
        collapsed
    } else {
        lines
    }
}

/// Parse text output produced by `ZCL_ENH_SOURCE_RUN` into structured ENHO entries.
pub fn parse_classrun_dump(raw: &str) -> Vec<EnhoEntry> {
    let lines = normalize_classrun_lines(raw);
    let mut entries: Vec<EnhoEntry> = Vec::new();
    let mut current: Option<EnhoEntry> = None;
    let mut current_hook: Option<EnhoHookImpl> = None;

    let flush_hook = |entry: &mut Option<EnhoEntry>, hook: &mut Option<EnhoHookImpl>| {
        if let (Some(e), Some(h)) = (entry.as_mut(), hook.take()) {
            e.hooks.push(h);
        }
    };

    let flush_entry = |entries: &mut Vec<EnhoEntry>,
                       entry: &mut Option<EnhoEntry>,
                       hook: &mut Option<EnhoHookImpl>| {
        flush_hook(entry, hook);
        if let Some(e) = entry.take() {
            entries.push(e);
        }
    };

    for line in lines {
        let trimmed = line.trim();
        if trimmed == "=== END ===" || trimmed.starts_with("SKIPPED EMPTY:") {
            flush_entry(&mut entries, &mut current, &mut current_hook);
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("=== ENHO ") {
            if let Some(name) = rest.strip_suffix("===") {
                flush_entry(&mut entries, &mut current, &mut current_hook);
                current = Some(EnhoEntry {
                    name: name.trim().to_ascii_uppercase(),
                    package: String::new(),
                    object_info: String::new(),
                    hooks: Vec::new(),
                });
                continue;
            }
        }

        let Some(entry) = current.as_mut() else {
            continue;
        };

        if current_hook.is_none() {
            if let Some(pkg) = trimmed.strip_prefix("PACKAGE:") {
                entry.package = pkg.trim().to_string();
                continue;
            }
            if let Some(obj) = trimmed.strip_prefix("OBJECT:") {
                entry.object_info = obj.trim().to_string();
                continue;
            }
        }

        if let Some(pos_raw) = trimmed.strip_prefix("--- POSITION:") {
            flush_hook(&mut current, &mut current_hook);
            let pos = pos_raw.trim().trim_end_matches("---").trim().to_string();
            current_hook = Some(EnhoHookImpl {
                position: pos,
                extid: None,
                source_lines: Vec::new(),
            });
            continue;
        }

        if let Some(hook) = current_hook.as_mut() {
            if hook.extid.is_none() && hook.source_lines.is_empty() {
                if let Some(extid) = trimmed.strip_prefix("EXTID:") {
                    hook.extid = Some(extid.trim().to_string());
                    continue;
                }
            }
            hook.source_lines.push(line);
        }
    }

    flush_entry(&mut entries, &mut current, &mut current_hook);
    entries
}

/// Execute `GET /sap/bc/adt/oo/classrun/{runner_class}` (read-only) and format ENHO results.
pub async fn read_enhancements(
    t: &dyn AdtTransport,
    runner_class: &str,
    enho_name: Option<&str>,
    max_results: usize,
) -> Result<String> {
    let runner_upper = validate_runner_class(runner_class)?;
    let uri = classrun_uri(&runner_upper)?;
    let req = AdtRequest::get(uri).with_header("Accept", "text/plain");
    let resp = match t.request(req).await {
        Ok(r) => read::ensure_success(r).map_err(|e| {
            if is_not_found_error(&e) {
                se24_setup_error(&runner_upper, &e.to_string())
            } else {
                e
            }
        })?,
        Err(e) => {
            return Err(if is_not_found_error(&e) {
                se24_setup_error(&runner_upper, &e.to_string())
            } else {
                e
            });
        }
    };

    let entries = parse_classrun_dump(&resp.body);
    if entries.is_empty() {
        let preview: String = resp.body.trim().chars().take(600).collect();
        if preview.is_empty() {
            return Ok(format!(
                "Classrun `{runner_upper}` returned empty output (no matching ENHO objects)."
            ));
        }
        return Ok(format!(
            "## Classrun Output (`{runner_upper}`)\n\n```text\n{preview}\n```"
        ));
    }

    let query = enho_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());

    if let Some(q) = query {
        let exact: Vec<&EnhoEntry> = entries.iter().filter(|e| e.name == q).collect();
        let matched: Vec<&EnhoEntry> = if !exact.is_empty() {
            exact
        } else {
            entries.iter().filter(|e| e.name.contains(&q)).collect()
        };

        if matched.is_empty() {
            return Ok(format!(
                "No ENHO implementation matching `{q}` found in `{runner_upper}` output ({} total non-empty customer ENHO objects).",
                entries.len()
            ));
        }

        let limit = max_results.clamp(1, 20);
        let mut out = Vec::new();
        out.push(format!(
            "## Enhancement Implementations Matching `{q}` ({} matched, showing {})",
            matched.len(),
            matched.len().min(limit)
        ));
        for entry in matched.into_iter().take(limit) {
            out.push(String::new());
            out.push(format!("### ENHO `{}`", entry.name));
            if !entry.package.is_empty() {
                out.push(format!("- **Package:** `{}`", entry.package));
            }
            if !entry.object_info.is_empty() {
                out.push(format!("- **Target:** `{}`", entry.object_info));
            }
            for (idx, hook) in entry.hooks.iter().enumerate() {
                let ext_label = hook
                    .extid
                    .as_deref()
                    .map(|id| format!(" (EXTID `{id}`)"))
                    .unwrap_or_default();
                out.push(format!(
                    "\n#### Hook #{}{} — `full_name`: `{}`",
                    idx + 1,
                    ext_label,
                    hook.position
                ));
                out.push("```abap".to_string());
                if hook.source_lines.is_empty() {
                    out.push("* (empty)".to_string());
                } else {
                    out.push(hook.source_lines.join("\n"));
                }
                out.push("```".to_string());
            }
        }
        return Ok(out.join("\n"));
    }

    let limit = max_results.clamp(1, 200);
    let shown = entries.len().min(limit);
    let mut lines = vec![
        format!(
            "## Customer ENHO Implementations ({shown} shown / {} non-empty via `{runner_upper}`)",
            entries.len()
        ),
        String::new(),
        "| ENHO Name | Package | Target Object | Hooks |".to_string(),
        "|---|---|---|---:|".to_string(),
    ];
    for entry in entries.iter().take(limit) {
        let pkg = entry.package.replace('|', "\\|");
        let obj = entry.object_info.replace('|', "\\|");
        lines.push(format!(
            "| `{}` | `{pkg}` | `{obj}` | {} |",
            entry.name,
            entry.hooks.len()
        ));
    }
    lines.push(String::new());
    lines.push(
        "> Pass `enho_name` to `EnhancementRead` to inspect full ABAP source and exact hook `full_name` positions."
            .to_string(),
    );
    Ok(lines.join("\n"))
}

fn format_abap_string_expr(text: &str) -> String {
    if text.is_empty() {
        return "``".to_string();
    }

    // Keep each ABAP source line comfortably under SAP's 255-character editor line limit.
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch == '`' {
            cur.push_str("``");
        } else {
            cur.push(ch);
        }
        if cur.len() >= 180 {
            chunks.push(format!("`{cur}`"));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        chunks.push(format!("`{cur}`"));
    }

    chunks.join(" &&\n          ")
}

/// Build the temporary ABAP `update_hook_impl( ... ).` dispatch block to inject into
/// `ZCL_ENH_SOURCE_RUN`.
pub fn build_dispatch_snippet(
    enho_name: &str,
    full_name: &str,
    source: &str,
    transport: Option<&str>,
    dry_run: bool,
    activate: bool,
) -> Result<String> {
    let enho = validate_enho_name(enho_name)?;
    let full = full_name.trim();
    if full.is_empty() {
        return Err(AppError::Validation("'full_name' cannot be empty.".into()));
    }
    if full.contains('\n') || full.contains('\r') || full.contains('\0') {
        return Err(AppError::Validation(
            "'full_name' contains invalid control characters.".into(),
        ));
    }
    let tr = validate_transport_opt(transport)?;

    let source_rows: Vec<String> = source
        .replace("\r\n", "\n")
        .split('\n')
        .map(|line| format!("        ( {} )", format_abap_string_expr(line)))
        .collect();

    let tr_expr = match tr {
        Some(t) => format!("'{t}'"),
        None => "space".to_string(),
    };
    let dry_expr = if dry_run { "abap_true" } else { "abap_false" };
    let act_expr = if activate { "abap_true" } else { "abap_false" };
    let full_expr = format_abap_string_expr(full);

    Ok(format!(
        "    update_hook_impl(\n      \
             iv_name      = '{enho}'\n      \
             iv_full_name = {full_expr}\n      \
             it_source    = VALUE rswsourcet(\n{rows}\n      )\n      \
             iv_trkorr    = {tr_expr}\n      \
             iv_dry_run   = {dry_expr}\n      \
             iv_activate  = {act_expr}\n      \
             io_out       = out ).",
        rows = source_rows.join("\n")
    ))
}

/// Replace the body between `*>>MCP_DISPATCH_START` and `*<<MCP_DISPATCH_END` markers.
pub fn replace_dispatch_block(runner_source: &str, replacement_body: &str) -> Result<String> {
    let line_sep = if runner_source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let normalized = runner_source.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();

    let start_idx = lines
        .iter()
        .position(|l| l.trim() == DISPATCH_START)
        .ok_or_else(|| {
            AppError::Config(format!(
                "Helper class is missing '{DISPATCH_START}' marker. Update it from `abap/ZCL_ENH_SOURCE_RUN.abap` in SE24."
            ))
        })?;
    let end_idx = lines
        .iter()
        .position(|l| l.trim() == DISPATCH_END)
        .ok_or_else(|| {
            AppError::Config(format!(
                "Helper class is missing '{DISPATCH_END}' marker. Update it from `abap/ZCL_ENH_SOURCE_RUN.abap` in SE24."
            ))
        })?;

    if end_idx <= start_idx {
        return Err(AppError::Config(format!(
            "Invalid marker order in helper class: '{DISPATCH_END}' appears before '{DISPATCH_START}'."
        )));
    }

    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 16);
    for l in &lines[..=start_idx] {
        out.push((*l).to_string());
    }
    for l in replacement_body.replace("\r\n", "\n").split('\n') {
        out.push(l.to_string());
    }
    for l in &lines[end_idx..] {
        out.push((*l).to_string());
    }
    Ok(out.join(line_sep))
}

async fn resolve_enho_package(
    t: &dyn AdtTransport,
    enho_upper: &str,
    explicit_pkg: Option<&str>,
) -> Result<String> {
    if let Some(p) = explicit_pkg.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(p.to_ascii_uppercase());
    }

    let sql = format!(
        "SELECT DEVCLASS FROM TADIR WHERE PGMID = 'R3TR' AND OBJECT = 'ENHO' AND OBJ_NAME = '{enho_upper}'"
    );
    let rows = read::run_sql_query(t, &sql, 5).await?;
    let found = rows
        .into_iter()
        .find_map(|row| row.get("DEVCLASS").cloned())
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());

    found.ok_or_else(|| {
        AppError::Safety(format!(
            "Cannot determine TADIR package for ENHO '{enho_upper}'; provide 'package' explicitly."
        ))
    })
}

/// Update an ENHO hook implementation by temporarily dispatching through `$TMP` helper class
/// `ZCL_ENH_SOURCE_RUN` and unconditionally restoring the helper class to read-only mode.
pub async fn update_enhancement(
    t: &dyn AdtTransport,
    cfg: &SapConfig,
    params: EnhoUpdateParams<'_>,
) -> Result<String> {
    if cfg.readonly {
        return Err(AppError::Safety(
            "Server is running in --readonly mode; EnhancementUpdate is disabled.".into(),
        ));
    }
    if !cfg.enable_enho_write {
        return Err(AppError::Safety(
            "EnhancementUpdate is disabled by default. Restart with --enable-enho-write (DEV systems only) to permit modifying ENHO hook implementations."
                .into(),
        ));
    }

    let enho_upper = validate_enho_name(params.enho_name)?;
    let tr_clean = validate_transport_opt(params.transport)?;
    let runner_raw = params
        .runner_class
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.enho_runner_class);
    let runner_upper = validate_runner_class(runner_raw)?;

    // 1. Resolve ENHO target package and validate SafetyPolicy BEFORE touching runner class.
    let enho_pkg = resolve_enho_package(t, &enho_upper, params.package).await?;
    cfg.safety_policy()
        .check_write(&enho_pkg, &enho_upper, tr_clean.as_deref())?;

    // 2. Ensure helper runner class exists and strictly resides in a local $ package.
    let runner_pkg = match read::object_package(t, "CLAS", &runner_upper, None).await {
        Ok(Some(pkg)) => pkg.trim().to_ascii_uppercase(),
        Ok(None) => {
            return Err(AppError::Safety(format!(
                "Cannot determine package for helper class '{runner_upper}'. Create it in $TMP in SE24."
            )));
        }
        Err(e) if is_not_found_error(&e) => {
            return Err(se24_setup_error(&runner_upper, &e.to_string()));
        }
        Err(e) => return Err(e),
    };
    if !runner_pkg.starts_with('$') {
        return Err(AppError::Safety(format!(
            "Refusing to mutate helper class '{runner_upper}' in non-local package '{runner_pkg}'. Move it to '$TMP' (Local Object) in SE24 first."
        )));
    }

    // 3. Read current runner source and ensure dispatch markers exist.
    let original_runner_src = read::get_source(t, "CLAS", &runner_upper, None, None)
        .await
        .map_err(|e| {
            if is_not_found_error(&e) {
                se24_setup_error(&runner_upper, &e.to_string())
            } else {
                e
            }
        })?;
    let snippet = build_dispatch_snippet(
        &enho_upper,
        params.full_name,
        params.source,
        tr_clean.as_deref(),
        params.dry_run,
        params.activate,
    )?;
    let patched_runner_src = replace_dispatch_block(&original_runner_src, &snippet)?;

    // Dedicated $TMP-only policy for writing/restoring the helper runner class.
    let local_runner_policy = SafetyPolicy {
        readonly: false,
        write_packages: vec!["$*".to_string()],
        require_transport: true,
    };

    // 4. Patch helper class -> execute classrun -> UNCONDITIONALLY restore original source.
    write::write_source(
        t,
        &local_runner_policy,
        "CLAS",
        &runner_upper,
        &patched_runner_src,
        Some("$TMP"),
        None,
        true,
        None,
        None,
    )
    .await?;

    let uri = classrun_uri(&runner_upper)?;
    let run_res = match t
        .request(AdtRequest::get(uri).with_header("Accept", "text/plain"))
        .await
    {
        Ok(resp) => read::ensure_success(resp).map(|r| r.body),
        Err(e) => Err(e),
    };

    let restore_res = write::write_source(
        t,
        &local_runner_policy,
        "CLAS",
        &runner_upper,
        &original_runner_src,
        Some("$TMP"),
        None,
        true,
        None,
        None,
    )
    .await;

    let restore_warning = match &restore_res {
        Ok(_) => String::new(),
        Err(re) => format!(
            "\n\n> **CRITICAL WARNING:** Failed to automatically restore `{runner_upper}` back to read-only `dump_all( out ).` ({re}). Reset lines between `{DISPATCH_START}` and `{DISPATCH_END}` in SE24 immediately."
        ),
    };

    match run_res {
        Ok(body) => {
            let cleaned = normalize_classrun_lines(&body)
                .into_iter()
                .filter(|l| !l.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            let mode_label = if params.dry_run {
                "DRY RUN"
            } else {
                "EXECUTED"
            };
            let failed_in_abap = cleaned
                .lines()
                .any(|l| l.trim().eq_ignore_ascii_case("STATUS: ERROR"));

            let report = format!(
                "## EnhancementUpdate ({mode_label}): `{enho_upper}`\n\
                 - **Runner Class:** `{runner_upper}` (`{runner_pkg}`, restored to read-only)\n\
                 - **ENHO Package:** `{enho_pkg}`\n\
                 - **Position:** `{}`\n\n\
                 ```text\n{cleaned}\n```{restore_warning}",
                params.full_name.trim()
            );

            if failed_in_abap {
                Err(AppError::Validation(report))
            } else {
                Ok(report)
            }
        }
        Err(e) => Err(AppError::Rfc(format!(
            "Failed executing helper classrun `{runner_upper}`: {e}{restore_warning}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConnectionType;
    use crate::transport::AdtResponse;
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const SAMPLE_RUNNER_SRC: &str = r#"CLASS zcl_enh_source_run DEFINITION PUBLIC FINAL CREATE PUBLIC.
  PUBLIC SECTION.
    INTERFACES if_oo_adt_classrun.
ENDCLASS.
CLASS zcl_enh_source_run IMPLEMENTATION.
  METHOD if_oo_adt_classrun~main.
*>>MCP_DISPATCH_START
    dump_all( out ).
*<<MCP_DISPATCH_END
  ENDMETHOD.
ENDCLASS."#;

    #[test]
    fn parses_classrun_dump_with_double_newlines_and_filters() {
        let raw = [
            "ENHO count: 2",
            "",
            "=== ENHO ZMY_ENH_ONE ===",
            "",
            "PACKAGE: ZDEV",
            "",
            "OBJECT: CLAS CL_STD PROGRAM: CL_STD========================CP",
            "",
            r"--- POSITION: \TY:CL_STD\ME:RUN\SE:BEGIN\EI ---",
            "",
            "EXTID: 1",
            "",
            "  DATA lv_flag TYPE abap_bool.",
            "",
            "  lv_flag = abap_true.",
            "",
            "=== ENHO ZMY_ENH_TWO ===",
            "",
            "PACKAGE: ZFI",
            "",
            "OBJECT: PROG SAPMF05A PROGRAM: SAPMF05A",
            "",
            r"--- POSITION: \PR:SAPMF05A\EX:ENH_01\EI",
            "",
            "  WRITE 'HI'.",
            "",
            "SKIPPED EMPTY: 0",
            "",
            "=== END ===",
        ]
        .join("\r\n");

        let entries = parse_classrun_dump(&raw);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "ZMY_ENH_ONE");
        assert_eq!(entries[0].package, "ZDEV");
        assert_eq!(
            entries[0].hooks[0].position,
            r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI"
        );
        assert_eq!(entries[0].hooks[0].extid.as_deref(), Some("1"));
        assert_eq!(
            entries[0].hooks[0].source_lines,
            vec!["  DATA lv_flag TYPE abap_bool.", "  lv_flag = abap_true."]
        );
        assert_eq!(entries[1].name, "ZMY_ENH_TWO");
        assert_eq!(entries[1].hooks[0].position, r"\PR:SAPMF05A\EX:ENH_01\EI");
        assert_eq!(entries[1].hooks[0].extid, None);
    }

    #[test]
    fn classrun_output_xml_entities_are_decoded() {
        let raw = "=== ENHO ZENH_X ===\r\nPACKAGE: ZPKG\r\nOBJECT: PROG SAPMX PROGRAM: SAPMX\r\n--- POSITION: \\PR:SAPMX\\SE:END\\EI ---\r\n*&amp;----\r\n  IF a &lt; b.\r\n=== END ===";
        let entries = parse_classrun_dump(raw);
        let src = entries[0].hooks[0].source_lines.join("\n");
        assert!(src.contains("*&----"), "got: {src}");
        assert!(src.contains("IF a < b."), "got: {src}");
    }

    #[test]
    fn classrun_output_with_bare_ampersand_is_not_decoded() {
        assert!(!looks_xml_escaped("x & y &lt;"));
        assert!(looks_xml_escaped("x &amp; y &lt; &#123;"));
        assert!(!looks_xml_escaped("no entities"));
    }

    #[test]
    fn build_dispatch_snippet_escapes_backticks_and_wraps_long_lines() {
        let long_line = "X".repeat(250);
        let src = format!("DATA lv_s TYPE string VALUE `hi`.\n{long_line}");
        let snippet = build_dispatch_snippet(
            "zmy_enh",
            r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI",
            &src,
            Some("devk900001"),
            false,
            true,
        )
        .unwrap();

        assert!(snippet.contains("iv_name      = 'ZMY_ENH'"));
        assert!(snippet.contains("iv_trkorr    = 'DEVK900001'"));
        assert!(snippet.contains("iv_dry_run   = abap_false"));
        assert!(snippet.contains("``hi``"));
        assert!(snippet.contains("&&"));
        assert!(snippet.lines().all(|l| l.len() <= 240));
    }

    #[test]
    fn replace_dispatch_block_validates_markers() {
        let patched = replace_dispatch_block(SAMPLE_RUNNER_SRC, "    write_something( ).").unwrap();
        assert!(
            patched.contains("*>>MCP_DISPATCH_START\n    write_something( ).\n*<<MCP_DISPATCH_END")
        );
        assert!(!patched.contains("dump_all( out )."));

        let missing = replace_dispatch_block("CLASS foo DEFINITION.", "bar").unwrap_err();
        assert!(missing.to_string().contains(DISPATCH_START));
    }

    struct MockEnhoTransport {
        runner_package: String,
        fail_classrun: bool,
        calls: Mutex<Vec<(String, String, String)>>,
    }

    impl MockEnhoTransport {
        fn new(runner_package: &str, fail_classrun: bool) -> Self {
            Self {
                runner_package: runner_package.to_string(),
                fail_classrun,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl AdtTransport for MockEnhoTransport {
        async fn request(&self, req: AdtRequest) -> Result<AdtResponse> {
            let body_copy = req.body.clone().unwrap_or_default();
            self.calls
                .lock()
                .unwrap()
                .push((req.method.clone(), req.url.clone(), body_copy));

            if req.url.contains("datapreview/freestyle") {
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: r#"<dataPreview:tableData><dataPreview:columns><dataPreview:metadata dataPreview:name="DEVCLASS"/><dataPreview:dataSet><dataPreview:data>ZDEV</dataPreview:data></dataPreview:dataSet></dataPreview:columns></dataPreview:tableData>"#.into(),
                });
            }
            if req.method == "GET" && req.url == "/sap/bc/adt/oo/classes/zcl_enh_source_run" {
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: format!(
                        r#"<class:abapClass><adtcore:packageRef adtcore:name="{}"/></class:abapClass>"#,
                        self.runner_package
                    ),
                });
            }
            if req.method == "GET"
                && req.url == "/sap/bc/adt/oo/classes/zcl_enh_source_run/source/main"
            {
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: SAMPLE_RUNNER_SRC.to_string(),
                });
            }
            if req.method == "POST"
                && req
                    .params
                    .iter()
                    .any(|(k, v)| k == "_action" && v == "LOCK")
            {
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: "<DATA><LOCK_HANDLE>LK_ENHO</LOCK_HANDLE></DATA>".into(),
                });
            }
            if req.method == "GET" && req.url == "/sap/bc/adt/oo/classrun/ZCL_ENH_SOURCE_RUN" {
                if self.fail_classrun {
                    return Err(AppError::Http {
                        status: 500,
                        message: "Simulated classrun dump".into(),
                    });
                }
                return Ok(AdtResponse {
                    status: 200,
                    status_text: "OK".into(),
                    headers: HashMap::new(),
                    body: "STATUS: DRY_RUN\n\nENHO: ZMY_ENH\n\nOLD_LINES: 2\n\nNEW_LINES: 1".into(),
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

    fn base_cfg(readonly: bool, enable_enho_write: bool) -> SapConfig {
        SapConfig {
            url: "https://sap.example.com:443".into(),
            client: "100".into(),
            username: "DEVUSER".into(),
            password: "secret".into(),
            language: "EN".into(),
            connection_type: ConnectionType::Http,
            sysnr: "00".into(),
            readonly,
            write_packages: vec!["Z*".into(), "$TMP".into()],
            require_transport: true,
            insecure: false,
            timeout_secs: 10,
            enho_runner_class: "ZCL_ENH_SOURCE_RUN".into(),
            enable_enho_write,
            disable_sql: false,
            sql_allowed_tables: vec![],
            sql_blocked_tables: vec![],
        }
    }

    #[tokio::test]
    async fn update_enhancement_blocked_without_opt_in_flag() {
        let t = MockEnhoTransport::new("$TMP", false);
        let cfg = base_cfg(false, false);
        let err = update_enhancement(
            &t,
            &cfg,
            EnhoUpdateParams {
                enho_name: "ZMY_ENH",
                full_name: r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI",
                source: "BREAK-POINT.",
                package: Some("ZDEV"),
                transport: Some("DEVK900001"),
                dry_run: true,
                activate: true,
                runner_class: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Safety(_)));
        assert!(err.to_string().contains("--enable-enho-write"));
        assert!(t.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn update_enhancement_rejects_non_local_runner_class() {
        let t = MockEnhoTransport::new("ZDEV_PROD", false);
        let cfg = base_cfg(false, true);
        let err = update_enhancement(
            &t,
            &cfg,
            EnhoUpdateParams {
                enho_name: "ZMY_ENH",
                full_name: r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI",
                source: "BREAK-POINT.",
                package: Some("ZDEV"),
                transport: Some("DEVK900001"),
                dry_run: true,
                activate: true,
                runner_class: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Safety(_)));
        assert!(err.to_string().contains("$TMP"));
    }

    #[tokio::test]
    async fn update_enhancement_writes_runs_and_always_restores_runner() {
        // Success case
        let t_ok = MockEnhoTransport::new("$TMP", false);
        let cfg = base_cfg(false, true);
        let out = update_enhancement(
            &t_ok,
            &cfg,
            EnhoUpdateParams {
                enho_name: "ZMY_ENH",
                full_name: r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI",
                source: "MESSAGE 'OK' TYPE 'S'.",
                package: None,
                transport: Some("DEVK900001"),
                dry_run: true,
                activate: true,
                runner_class: None,
            },
        )
        .await
        .unwrap();
        assert!(out.contains("STATUS: DRY_RUN"));

        let puts_ok: Vec<String> = t_ok
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, u, _)| m == "PUT" && u.ends_with("/source/main"))
            .map(|(_, _, b)| b.clone())
            .collect();
        assert_eq!(puts_ok.len(), 2);
        assert!(puts_ok[0].contains("update_hook_impl("));
        assert!(puts_ok[1].contains("dump_all( out )."));

        // Failure case: classrun returns HTTP 500 -> runner class STILL restored!
        let t_fail = MockEnhoTransport::new("$TMP", true);
        let err = update_enhancement(
            &t_fail,
            &cfg,
            EnhoUpdateParams {
                enho_name: "ZMY_ENH",
                full_name: r"\TY:CL_STD\ME:RUN\SE:BEGIN\EI",
                source: "MESSAGE 'OK' TYPE 'S'.",
                package: Some("ZDEV"),
                transport: Some("DEVK900001"),
                dry_run: true,
                activate: true,
                runner_class: None,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Simulated classrun dump"));

        let puts_fail: Vec<String> = t_fail
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, u, _)| m == "PUT" && u.ends_with("/source/main"))
            .map(|(_, _, b)| b.clone())
            .collect();
        assert_eq!(puts_fail.len(), 2);
        assert!(puts_fail[1].contains("dump_all( out )."));
    }
}
