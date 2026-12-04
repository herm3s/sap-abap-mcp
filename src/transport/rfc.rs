use crate::config::SapConfig;
use crate::error::{AppError, Result};
use crate::transport::http::extract_error_message;
use crate::transport::{AdtRequest, AdtResponse, AdtTransport, SessionMode};
use async_trait::async_trait;
use libloading::Library;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, OsString};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

type RfcRc = u32;
type RfcConnectionHandle = *mut c_void;
type RfcFunctionDescHandle = *mut c_void;
type RfcFunctionHandle = *mut c_void;
type DataContainerHandle = *mut c_void;
type RfcStructureHandle = *mut c_void;
type RfcTableHandle = *mut c_void;

const RFC_OK: RfcRc = 0;
const RFC_COMMUNICATION_FAILURE: RfcRc = 1;
const RFC_CLOSED: RfcRc = 6;
const RFC_INVALID_HANDLE: RfcRc = 14;
const RFC_CONNECTION_BROKEN: RfcRc = 18;
const RFC_BUFFER_TOO_SMALL: RfcRc = 23;

#[repr(C)]
struct RfcConnectionParam {
    name: *const u16,
    value: *const u16,
}

#[repr(C)]
struct RfcErrorInfo {
    code: u32,
    group: u32,
    key: [u16; 128],
    message: [u16; 512],
    abap_msg_class: [u16; 21],
    abap_msg_type: [u16; 2],
    abap_msg_number: [u16; 4],
    abap_msg_v1: [u16; 51],
    abap_msg_v2: [u16; 51],
    abap_msg_v3: [u16; 51],
    abap_msg_v4: [u16; 51],
    _padding: [u8; 1024],
}

impl Default for RfcErrorInfo {
    fn default() -> Self {
        // SAFETY: RfcErrorInfo is a plain-old-data C struct of integers and arrays.
        unsafe { std::mem::zeroed() }
    }
}

type FnRfcOpenConnection =
    unsafe extern "C" fn(*const RfcConnectionParam, u32, *mut RfcErrorInfo) -> RfcConnectionHandle;
type FnRfcCloseConnection = unsafe extern "C" fn(RfcConnectionHandle, *mut RfcErrorInfo) -> RfcRc;
type FnRfcIsConnectionHandleValid =
    unsafe extern "C" fn(RfcConnectionHandle, *mut i32, *mut RfcErrorInfo) -> RfcRc;
type FnRfcGetFunctionDesc = unsafe extern "C" fn(
    RfcConnectionHandle,
    *const u16,
    *mut RfcErrorInfo,
) -> RfcFunctionDescHandle;
type FnRfcCreateFunction =
    unsafe extern "C" fn(RfcFunctionDescHandle, *mut RfcErrorInfo) -> RfcFunctionHandle;
type FnRfcDestroyFunction = unsafe extern "C" fn(RfcFunctionHandle, *mut RfcErrorInfo) -> RfcRc;
type FnRfcGetStructure = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *mut RfcStructureHandle,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcGetTable = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *mut RfcTableHandle,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcAppendNewRow =
    unsafe extern "C" fn(RfcTableHandle, *mut RfcErrorInfo) -> RfcStructureHandle;
type FnRfcGetRowCount = unsafe extern "C" fn(RfcTableHandle, *mut u32, *mut RfcErrorInfo) -> RfcRc;
type FnRfcMoveTo = unsafe extern "C" fn(RfcTableHandle, u32, *mut RfcErrorInfo) -> RfcRc;
type FnRfcGetCurrentRow =
    unsafe extern "C" fn(RfcTableHandle, *mut RfcErrorInfo) -> RfcStructureHandle;
type FnRfcSetString = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *const u16,
    u32,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcSetXString = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *const u8,
    u32,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcGetStringLength =
    unsafe extern "C" fn(DataContainerHandle, *const u16, *mut u32, *mut RfcErrorInfo) -> RfcRc;
type FnRfcGetString = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *mut u16,
    u32,
    *mut u32,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcGetXString = unsafe extern "C" fn(
    DataContainerHandle,
    *const u16,
    *mut u8,
    u32,
    *mut u32,
    *mut RfcErrorInfo,
) -> RfcRc;
type FnRfcInvoke =
    unsafe extern "C" fn(RfcConnectionHandle, RfcFunctionHandle, *mut RfcErrorInfo) -> RfcRc;

struct RfcApi {
    open_connection: FnRfcOpenConnection,
    close_connection: FnRfcCloseConnection,
    is_connection_handle_valid: FnRfcIsConnectionHandleValid,
    get_function_desc: FnRfcGetFunctionDesc,
    create_function: FnRfcCreateFunction,
    destroy_function: FnRfcDestroyFunction,
    get_structure: FnRfcGetStructure,
    get_table: FnRfcGetTable,
    append_new_row: FnRfcAppendNewRow,
    get_row_count: FnRfcGetRowCount,
    move_to: FnRfcMoveTo,
    get_current_row: FnRfcGetCurrentRow,
    set_string: FnRfcSetString,
    set_xstring: FnRfcSetXString,
    get_string_length: FnRfcGetStringLength,
    get_string: FnRfcGetString,
    get_xstring: FnRfcGetXString,
    invoke: FnRfcInvoke,
}

impl RfcApi {
    unsafe fn load(lib: &Library) -> Result<Self> {
        unsafe fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T> {
            let s = lib.get::<T>(name).map_err(|e| {
                let label = String::from_utf8_lossy(name)
                    .trim_end_matches('\0')
                    .to_string();
                AppError::Rfc(format!("Missing SAP NW RFC symbol '{label}': {e}"))
            })?;
            Ok(*s)
        }

        Ok(Self {
            open_connection: sym(lib, b"RfcOpenConnection\0")?,
            close_connection: sym(lib, b"RfcCloseConnection\0")?,
            is_connection_handle_valid: sym(lib, b"RfcIsConnectionHandleValid\0")?,
            get_function_desc: sym(lib, b"RfcGetFunctionDesc\0")?,
            create_function: sym(lib, b"RfcCreateFunction\0")?,
            destroy_function: sym(lib, b"RfcDestroyFunction\0")?,
            get_structure: sym(lib, b"RfcGetStructure\0")?,
            get_table: sym(lib, b"RfcGetTable\0")?,
            append_new_row: sym(lib, b"RfcAppendNewRow\0")?,
            get_row_count: sym(lib, b"RfcGetRowCount\0")?,
            move_to: sym(lib, b"RfcMoveTo\0")?,
            get_current_row: sym(lib, b"RfcGetCurrentRow\0")?,
            set_string: sym(lib, b"RfcSetString\0")?,
            set_xstring: sym(lib, b"RfcSetXString\0")?,
            get_string_length: sym(lib, b"RfcGetStringLength\0")?,
            get_string: sym(lib, b"RfcGetString\0")?,
            get_xstring: sym(lib, b"RfcGetXString\0")?,
            invoke: sym(lib, b"RfcInvoke\0")?,
        })
    }
}

struct RfcSession {
    api: RfcApi,
    handle: RfcConnectionHandle,
    func_desc: RfcFunctionDescHandle,
    session_cookie: Option<String>,
    // Keep _lib last so it is dropped after Drop closes `handle`.
    _lib: Library,
}

// SAFETY: Access to RfcSession is serialized behind Arc<tokio::sync::Mutex<...>>
// and moved into spawn_blocking one caller at a time.
unsafe impl Send for RfcSession {}

impl Drop for RfcSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let mut err = RfcErrorInfo::default();
            // SAFETY: `self.handle` is a valid open handle and `_lib` is still loaded.
            unsafe {
                (self.api.close_connection)(self.handle, &mut err);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

struct FunctionGuard<'a> {
    api: &'a RfcApi,
    handle: RfcFunctionHandle,
}

impl Drop for FunctionGuard<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let mut err = RfcErrorInfo::default();
            // SAFETY: `self.handle` was created by `RfcCreateFunction`.
            unsafe {
                (self.api.destroy_function)(self.handle, &mut err);
            }
        }
    }
}

#[derive(Clone)]
struct RfcConnParams {
    ashost: String,
    sysnr: String,
    client: String,
    user: String,
    passwd: String,
    lang: String,
}

pub struct RfcTransport {
    params: RfcConnParams,
    session: Arc<Mutex<Option<RfcSession>>>,
}

impl RfcTransport {
    pub fn new(cfg: &SapConfig) -> Result<Self> {
        let params = RfcConnParams {
            ashost: cfg.host()?,
            sysnr: cfg.sysnr.clone(),
            client: cfg.client.clone(),
            user: cfg.username.clone(),
            passwd: cfg.password.clone(),
            lang: cfg.language.clone(),
        };

        Ok(Self {
            params,
            session: Arc::new(Mutex::new(None)),
        })
    }
}

#[async_trait]
impl AdtTransport for RfcTransport {
    async fn request(&self, req: AdtRequest) -> Result<AdtResponse> {
        let params = self.params.clone();
        let mut guard = self.session.clone().lock_owned().await;

        tokio::task::spawn_blocking(move || execute_rfc_request(&params, &mut guard, req))
            .await
            .map_err(|e| AppError::Rfc(format!("RFC blocking task failed: {e}")))?
    }

    async fn close(&self) {
        let mut guard = self.session.clone().lock_owned().await;
        let _ = tokio::task::spawn_blocking(move || {
            let _ = guard.take();
        })
        .await;
    }
}

fn execute_rfc_request(
    params: &RfcConnParams,
    slot: &mut Option<RfcSession>,
    req: AdtRequest,
) -> Result<AdtResponse> {
    ensure_session(params, slot)?;

    let first_attempt = {
        let session = slot.as_mut().expect("session initialized");
        invoke_adt_endpoint(session, &req)
    };

    match first_attempt {
        Ok(resp) => Ok(resp),
        Err(err) if should_reconnect(&err, slot.as_ref()) => {
            *slot = None;
            ensure_session(params, slot)?;
            let session = slot.as_mut().expect("session reinitialized");
            invoke_adt_endpoint(session, &req)
        }
        Err(err) => Err(err),
    }
}

fn should_reconnect(err: &AppError, slot: Option<&RfcSession>) -> bool {
    if !matches!(err, AppError::Rfc(_)) {
        return false;
    }
    match slot {
        None => true,
        Some(session) => {
            !is_connection_valid(&session.api, session.handle) || is_conn_loss_error(err)
        }
    }
}

fn is_conn_loss_error(err: &AppError) -> bool {
    match err {
        AppError::Rfc(msg) => {
            msg.contains("RFC_COMMUNICATION_FAILURE")
                || msg.contains("RFC_CLOSED")
                || msg.contains("RFC_INVALID_HANDLE")
                || msg.contains("RFC_CONNECTION_BROKEN")
                || msg.contains("code=1 ")
                || msg.contains("code=6 ")
                || msg.contains("code=14 ")
                || msg.contains("code=18 ")
        }
        _ => false,
    }
}

fn ensure_session(params: &RfcConnParams, slot: &mut Option<RfcSession>) -> Result<()> {
    if let Some(session) = slot.as_ref() {
        if !session.handle.is_null() && is_connection_valid(&session.api, session.handle) {
            return Ok(());
        }
    }

    *slot = None;
    let session = open_session(params)?;
    *slot = Some(session);
    Ok(())
}

fn is_connection_valid(api: &RfcApi, handle: RfcConnectionHandle) -> bool {
    if handle.is_null() {
        return false;
    }
    let mut is_valid: i32 = 0;
    let mut err = RfcErrorInfo::default();
    // SAFETY: `handle` is an RFC connection handle and pointers are valid.
    let rc = unsafe { (api.is_connection_handle_valid)(handle, &mut is_valid, &mut err) };
    rc == RFC_OK && is_valid != 0
}

fn candidate_library_paths() -> Vec<OsString> {
    let mut candidates = Vec::new();
    let home = std::env::var_os("SAPNWRFC_HOME").filter(|v| !v.is_empty());

    if cfg!(target_os = "windows") {
        if let Some(h) = home {
            candidates.push(
                PathBuf::from(h)
                    .join("lib")
                    .join("sapnwrfc.dll")
                    .into_os_string(),
            );
        }
        candidates.push(OsString::from("sapnwrfc.dll"));
    } else if cfg!(target_os = "macos") {
        if let Some(h) = home {
            candidates.push(
                PathBuf::from(h)
                    .join("lib")
                    .join("libsapnwrfc.dylib")
                    .into_os_string(),
            );
        }
        candidates.push(OsString::from("libsapnwrfc.dylib"));
    } else {
        if let Some(h) = home {
            candidates.push(
                PathBuf::from(h)
                    .join("lib")
                    .join("libsapnwrfc.so")
                    .into_os_string(),
            );
        }
        candidates.push(OsString::from("libsapnwrfc.so"));
    }

    candidates
}

fn load_nwrfc_library() -> Result<Library> {
    let candidates = candidate_library_paths();
    let mut errors = Vec::new();

    for candidate in &candidates {
        #[cfg(windows)]
        {
            let path = PathBuf::from(candidate);
            if path.is_absolute() {
                const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;
                // SAFETY: Loading dynamic library from explicit SAPNWRFC_HOME path.
                match unsafe {
                    libloading::os::windows::Library::load_with_flags(
                        candidate,
                        LOAD_WITH_ALTERED_SEARCH_PATH,
                    )
                } {
                    Ok(win_lib) => return Ok(Library::from(win_lib)),
                    Err(e) => {
                        errors.push(format!("{} ({e})", candidate.to_string_lossy()));
                        continue;
                    }
                }
            }
        }

        // SAFETY: Loading SAP NW RFC shared library dynamically at runtime.
        match unsafe { Library::new(candidate) } {
            Ok(lib) => return Ok(lib),
            Err(e) => errors.push(format!("{} ({e})", candidate.to_string_lossy())),
        }
    }

    Err(AppError::Rfc(format!(
        "Failed to load SAP NW RFC SDK library [tried: {}]. Set SAPNWRFC_HOME or add the SDK lib directory to PATH/LD_LIBRARY_PATH.",
        errors.join("; ")
    )))
}

fn open_session(params: &RfcConnParams) -> Result<RfcSession> {
    let lib = load_nwrfc_library()?;
    // SAFETY: `lib` is loaded and symbol signatures match SAP NW RFC SDK C ABI.
    let api = unsafe { RfcApi::load(&lib)? };

    let pairs = [
        ("ashost", params.ashost.as_str()),
        ("sysnr", params.sysnr.as_str()),
        ("client", params.client.as_str()),
        ("user", params.user.as_str()),
        ("passwd", params.passwd.as_str()),
        ("lang", params.lang.as_str()),
    ];

    let utf16_storage: Vec<(Vec<u16>, Vec<u16>)> = pairs
        .iter()
        .map(|(k, v)| (to_utf16_z(k), to_utf16_z(v)))
        .collect();

    let c_params: Vec<RfcConnectionParam> = utf16_storage
        .iter()
        .map(|(k, v)| RfcConnectionParam {
            name: k.as_ptr(),
            value: v.as_ptr(),
        })
        .collect();

    let mut err = RfcErrorInfo::default();
    // SAFETY: `c_params` and `utf16_storage` live for the duration of `RfcOpenConnection`.
    let handle =
        unsafe { (api.open_connection)(c_params.as_ptr(), c_params.len() as u32, &mut err) };
    if handle.is_null() {
        return Err(rfc_err("RfcOpenConnection", err.code, &err));
    }

    let func_name_z = to_utf16_z("SADT_REST_RFC_ENDPOINT");
    let mut desc_err = RfcErrorInfo::default();
    // SAFETY: `handle` is open and `func_name_z` is NUL-terminated UTF-16.
    let func_desc = unsafe { (api.get_function_desc)(handle, func_name_z.as_ptr(), &mut desc_err) };
    if func_desc.is_null() {
        let mut close_err = RfcErrorInfo::default();
        // SAFETY: Clean up open handle before returning error.
        unsafe {
            (api.close_connection)(handle, &mut close_err);
        }
        return Err(rfc_err(
            "RfcGetFunctionDesc(SADT_REST_RFC_ENDPOINT)",
            desc_err.code,
            &desc_err,
        ));
    }

    Ok(RfcSession {
        api,
        handle,
        func_desc,
        session_cookie: None,
        _lib: lib,
    })
}

fn invoke_adt_endpoint(session: &mut RfcSession, req: &AdtRequest) -> Result<AdtResponse> {
    let api = &session.api;
    let mut err = RfcErrorInfo::default();

    // SAFETY: `session.func_desc` is valid for the connection.
    let func_handle = unsafe { (api.create_function)(session.func_desc, &mut err) };
    if func_handle.is_null() {
        return Err(rfc_err("RfcCreateFunction", err.code, &err));
    }
    let _func_guard = FunctionGuard {
        api,
        handle: func_handle,
    };

    // Assemble REQUEST structure
    let req_struct = get_structure(api, func_handle, "REQUEST")?;
    let req_line = get_structure(api, req_struct, "REQUEST_LINE")?;

    let method = req.method.trim().to_ascii_uppercase();
    let uri = build_rfc_uri(&req.url, &req.params);
    set_string(api, req_line, "METHOD", &method)?;
    set_string(api, req_line, "URI", &uri)?;
    set_string(api, req_line, "VERSION", "HTTP/1.1")?;

    let req_headers_tbl = get_table(api, req_struct, "HEADER_FIELDS")?;
    let headers_to_send = build_rfc_request_headers(req, session.session_cookie.as_deref());
    for (name, value) in &headers_to_send {
        let mut row_err = RfcErrorInfo::default();
        // SAFETY: `req_headers_tbl` is a valid table handle.
        let row = unsafe { (api.append_new_row)(req_headers_tbl, &mut row_err) };
        if row.is_null() {
            return Err(rfc_err(
                "RfcAppendNewRow(HEADER_FIELDS)",
                row_err.code,
                &row_err,
            ));
        }
        set_string(api, row, "NAME", name)?;
        set_string(api, row, "VALUE", value)?;
    }

    if let Some(body) = &req.body {
        if !body.is_empty() {
            set_xstring(api, req_struct, "MESSAGE_BODY", body.as_bytes())?;
        }
    }

    // Invoke SADT_REST_RFC_ENDPOINT
    let mut inv_err = RfcErrorInfo::default();
    // SAFETY: Both handles are valid and populated.
    let rc = unsafe { (api.invoke)(session.handle, func_handle, &mut inv_err) };
    if rc != RFC_OK {
        return Err(rfc_err("RfcInvoke(SADT_REST_RFC_ENDPOINT)", rc, &inv_err));
    }

    // Parse RESPONSE structure
    let resp_struct = get_structure(api, func_handle, "RESPONSE")?;
    let status_line = get_structure(api, resp_struct, "STATUS_LINE")?;

    let status_str = get_string_with_fallback(api, status_line, "STATUS_CODE", "CODE")?;
    let raw_status: u16 = status_str.trim().parse().unwrap_or(0);
    let status_text = get_string_with_fallback(api, status_line, "REASON_PHRASE", "REASON")?;

    let resp_headers_tbl = get_table(api, resp_struct, "HEADER_FIELDS")?;
    let mut row_count: u32 = 0;
    let mut cnt_err = RfcErrorInfo::default();
    // SAFETY: `resp_headers_tbl` is valid.
    let rc = unsafe { (api.get_row_count)(resp_headers_tbl, &mut row_count, &mut cnt_err) };
    if rc != RFC_OK {
        return Err(rfc_err("RfcGetRowCount(HEADER_FIELDS)", rc, &cnt_err));
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut set_cookies: Vec<String> = Vec::new();

    for idx in 0..row_count {
        let mut mv_err = RfcErrorInfo::default();
        // SAFETY: `idx < row_count`.
        let rc = unsafe { (api.move_to)(resp_headers_tbl, idx, &mut mv_err) };
        if rc != RFC_OK {
            return Err(rfc_err("RfcMoveTo(HEADER_FIELDS)", rc, &mv_err));
        }
        let mut cur_err = RfcErrorInfo::default();
        // SAFETY: Cursor is positioned on a valid row.
        let row = unsafe { (api.get_current_row)(resp_headers_tbl, &mut cur_err) };
        if row.is_null() {
            return Err(rfc_err(
                "RfcGetCurrentRow(HEADER_FIELDS)",
                cur_err.code,
                &cur_err,
            ));
        }

        let name = get_string(api, row, "NAME")?.trim().to_ascii_lowercase();
        let value = get_string(api, row, "VALUE")?;
        if name == "set-cookie" {
            set_cookies.push(value.clone());
        }
        if !name.is_empty() {
            headers
                .entry(name)
                .and_modify(|existing| {
                    existing.push_str("; ");
                    existing.push_str(&value);
                })
                .or_insert(value);
        }
    }

    match req.session_mode {
        SessionMode::Stateful => {
            if !set_cookies.is_empty() {
                if let Some(cookie_hdr) = extract_cookie_header(&set_cookies) {
                    session.session_cookie = Some(cookie_hdr);
                }
            }
        }
        SessionMode::Stateless => {
            session.session_cookie = None;
        }
    }

    let body_bytes = get_xstring(api, resp_struct, "MESSAGE_BODY")?;
    let body = String::from_utf8_lossy(&body_bytes).into_owned();

    let status = resolve_rfc_status(raw_status, &body);
    if status >= 400 {
        return Err(AppError::Http {
            status,
            message: extract_error_message(status, &status_text, &body),
        });
    }

    Ok(AdtResponse {
        status,
        status_text,
        headers,
        body,
    })
}

fn get_structure(
    api: &RfcApi,
    container: DataContainerHandle,
    field: &str,
) -> Result<RfcStructureHandle> {
    let field_z = to_utf16_z(field);
    let mut out: RfcStructureHandle = std::ptr::null_mut();
    let mut err = RfcErrorInfo::default();
    // SAFETY: `container` is valid and `field_z` is NUL-terminated UTF-16.
    let rc = unsafe { (api.get_structure)(container, field_z.as_ptr(), &mut out, &mut err) };
    if rc != RFC_OK || out.is_null() {
        return Err(rfc_err(&format!("RfcGetStructure({field})"), rc, &err));
    }
    Ok(out)
}

fn get_table(api: &RfcApi, container: DataContainerHandle, field: &str) -> Result<RfcTableHandle> {
    let field_z = to_utf16_z(field);
    let mut out: RfcTableHandle = std::ptr::null_mut();
    let mut err = RfcErrorInfo::default();
    // SAFETY: `container` is valid and `field_z` is NUL-terminated UTF-16.
    let rc = unsafe { (api.get_table)(container, field_z.as_ptr(), &mut out, &mut err) };
    if rc != RFC_OK || out.is_null() {
        return Err(rfc_err(&format!("RfcGetTable({field})"), rc, &err));
    }
    Ok(out)
}

fn set_string(
    api: &RfcApi,
    container: DataContainerHandle,
    field: &str,
    value: &str,
) -> Result<()> {
    let field_z = to_utf16_z(field);
    let val_z = to_utf16_z(value);
    let len = val_z.len().saturating_sub(1) as u32;
    let mut err = RfcErrorInfo::default();
    // SAFETY: `val_z` has at least `len` u16 elements and a trailing NUL.
    let rc =
        unsafe { (api.set_string)(container, field_z.as_ptr(), val_z.as_ptr(), len, &mut err) };
    if rc != RFC_OK {
        return Err(rfc_err(&format!("RfcSetString({field})"), rc, &err));
    }
    Ok(())
}

fn set_xstring(
    api: &RfcApi,
    container: DataContainerHandle,
    field: &str,
    bytes: &[u8],
) -> Result<()> {
    let field_z = to_utf16_z(field);
    let mut err = RfcErrorInfo::default();
    // SAFETY: `bytes` slice pointer and length are valid.
    let rc = unsafe {
        (api.set_xstring)(
            container,
            field_z.as_ptr(),
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut err,
        )
    };
    if rc != RFC_OK {
        return Err(rfc_err(&format!("RfcSetXString({field})"), rc, &err));
    }
    Ok(())
}

fn get_string(api: &RfcApi, container: DataContainerHandle, field: &str) -> Result<String> {
    let field_z = to_utf16_z(field);
    let mut str_len: u32 = 0;
    let mut err = RfcErrorInfo::default();
    // SAFETY: `container` and `field_z` are valid.
    let rc =
        unsafe { (api.get_string_length)(container, field_z.as_ptr(), &mut str_len, &mut err) };
    if rc != RFC_OK {
        return Err(rfc_err(&format!("RfcGetStringLength({field})"), rc, &err));
    }
    if str_len == 0 {
        return Ok(String::new());
    }

    let mut buf = vec![0u16; str_len as usize + 1];
    let mut out_len: u32 = 0;
    let mut err2 = RfcErrorInfo::default();
    // SAFETY: `buf` has capacity `str_len + 1` code units (includes NUL terminator).
    let mut rc = unsafe {
        (api.get_string)(
            container,
            field_z.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut out_len,
            &mut err2,
        )
    };

    if is_buffer_too_small(rc, &err2) && out_len > 0 {
        buf.resize(out_len as usize + 1, 0);
        let mut retry_out: u32 = 0;
        let mut err3 = RfcErrorInfo::default();
        // SAFETY: Resized buffer accommodates `out_len + 1` code units.
        rc = unsafe {
            (api.get_string)(
                container,
                field_z.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut retry_out,
                &mut err3,
            )
        };
        if rc != RFC_OK {
            return Err(rfc_err(&format!("RfcGetString({field})"), rc, &err3));
        }
        out_len = retry_out;
    } else if rc != RFC_OK {
        return Err(rfc_err(&format!("RfcGetString({field})"), rc, &err2));
    }

    let used = (out_len as usize).min(buf.len());
    Ok(from_utf16_z(&buf[..used]))
}

fn get_string_with_fallback(
    api: &RfcApi,
    container: DataContainerHandle,
    primary: &str,
    fallback: &str,
) -> Result<String> {
    match get_string(api, container, primary) {
        Ok(val) => Ok(val),
        Err(_) => get_string(api, container, fallback),
    }
}

fn get_xstring(api: &RfcApi, container: DataContainerHandle, field: &str) -> Result<Vec<u8>> {
    let field_z = to_utf16_z(field);
    let mut buf = vec![0u8; 65536];
    let mut out_len: u32 = 0;
    let mut err = RfcErrorInfo::default();

    // SAFETY: `buf` is valid for 65536 bytes.
    let rc = unsafe {
        (api.get_xstring)(
            container,
            field_z.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut out_len,
            &mut err,
        )
    };

    if rc == RFC_OK {
        buf.truncate((out_len as usize).min(buf.len()));
        return Ok(buf);
    }

    if is_buffer_too_small(rc, &err) && out_len > 0 {
        buf.resize(out_len as usize, 0);
        let mut retry_len: u32 = 0;
        let mut err2 = RfcErrorInfo::default();
        // SAFETY: `buf` resized to exact `out_len` reported by `RfcGetXString`.
        let rc2 = unsafe {
            (api.get_xstring)(
                container,
                field_z.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut retry_len,
                &mut err2,
            )
        };
        if rc2 != RFC_OK {
            return Err(rfc_err(&format!("RfcGetXString({field})"), rc2, &err2));
        }
        buf.truncate((retry_len as usize).min(buf.len()));
        return Ok(buf);
    }

    Err(rfc_err(&format!("RfcGetXString({field})"), rc, &err))
}

fn is_buffer_too_small(rc: RfcRc, err: &RfcErrorInfo) -> bool {
    rc == RFC_BUFFER_TOO_SMALL
        || err.code == RFC_BUFFER_TOO_SMALL
        || from_utf16_z(&err.key) == "RFC_BUFFER_TOO_SMALL"
}

fn rfc_err(op: &str, rc: RfcRc, info: &RfcErrorInfo) -> AppError {
    let key = from_utf16_z(&info.key);
    let msg = from_utf16_z(&info.message);
    let code = if info.code != 0 { info.code } else { rc };
    let code_name = match code {
        RFC_COMMUNICATION_FAILURE => "RFC_COMMUNICATION_FAILURE",
        RFC_CLOSED => "RFC_CLOSED",
        RFC_INVALID_HANDLE => "RFC_INVALID_HANDLE",
        RFC_BUFFER_TOO_SMALL => "RFC_BUFFER_TOO_SMALL",
        RFC_CONNECTION_BROKEN => "RFC_CONNECTION_BROKEN",
        _ => "",
    };

    let mut detail = format!("{op} failed (code={code}");
    if !code_name.is_empty() {
        detail.push(' ');
        detail.push_str(code_name);
    }
    if !key.is_empty() {
        detail.push_str(", key=");
        detail.push_str(&key);
    }
    detail.push(')');
    if !msg.is_empty() {
        detail.push_str(": ");
        detail.push_str(&msg);
    }

    AppError::Rfc(detail)
}

pub(crate) fn to_utf16_z(s: &str) -> Vec<u16> {
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    out
}

pub(crate) fn from_utf16_z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub(crate) fn build_rfc_uri(raw_url: &str, params: &[(String, String)]) -> String {
    let base = if raw_url.is_empty() || raw_url.starts_with('/') {
        raw_url.to_string()
    } else {
        format!("/{raw_url}")
    };

    if params.is_empty() {
        return base;
    }

    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .finish();

    if query.is_empty() {
        base
    } else if base.contains('?') {
        format!("{base}&{query}")
    } else {
        format!("{base}?{query}")
    }
}

pub(crate) fn build_rfc_request_headers(
    req: &AdtRequest,
    session_cookie: Option<&str>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (k, v) in &req.headers {
        let lower = k.trim().to_ascii_lowercase();
        if !lower.is_empty() && seen.insert(lower) {
            out.push((k.clone(), v.clone()));
        }
    }

    if req.session_mode == SessionMode::Stateful {
        if seen.insert("x-sap-adt-sessiontype".to_string()) {
            out.push(("x-sap-adt-sessiontype".to_string(), "stateful".to_string()));
        }
        if let Some(cookie) = session_cookie.filter(|c| !c.trim().is_empty()) {
            if seen.insert("cookie".to_string()) {
                out.push(("Cookie".to_string(), cookie.to_string()));
            }
        }
    }

    let has_body = req.body.as_deref().map(|b| !b.is_empty()).unwrap_or(false);
    if has_body && seen.insert("content-type".to_string()) {
        out.push((
            "Content-Type".to_string(),
            "text/plain; charset=utf-8".to_string(),
        ));
    }

    out
}

pub(crate) fn extract_cookie_header(set_cookie_values: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    for raw in set_cookie_values {
        if let Some(kv) = raw.split(';').next() {
            let trimmed = kv.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("; "))
    }
}

pub(crate) fn resolve_rfc_status(raw_status: u16, body: &str) -> u16 {
    if raw_status != 0 {
        return raw_status;
    }

    if body.contains("<exc:exception") {
        if body.contains("ExceptionResourceNotFound") {
            404
        } else if body.contains("ExceptionResourceNoAuthorization") {
            403
        } else if body.contains("ExceptionResourceAlreadyExists") {
            409
        } else if body.contains("ExceptionResourceLocked") {
            423
        } else if body.contains("ExceptionBadRequest") {
            400
        } else if body.contains("ExceptionNotSupported") {
            501
        } else if body.contains("ExceptionConflict") {
            409
        } else {
            500
        }
    } else {
        200
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_roundtrip_and_nul_termination() {
        let encoded = to_utf16_z("ZCL_TEST_äöü");
        assert_eq!(encoded.last(), Some(&0));
        assert_eq!(from_utf16_z(&encoded), "ZCL_TEST_äöü");

        let with_trailing_garbage = [b'O' as u16, b'K' as u16, 0, b'X' as u16];
        assert_eq!(from_utf16_z(&with_trailing_garbage), "OK");
    }

    #[test]
    fn builds_rfc_uri_without_sap_client() {
        let uri = build_rfc_uri(
            "/sap/bc/adt/programs/programs/ZTEST",
            &[
                ("version".to_string(), "workingArea".to_string()),
                ("query".to_string(), "a b&c".to_string()),
            ],
        );
        assert_eq!(
            uri,
            "/sap/bc/adt/programs/programs/ZTEST?version=workingArea&query=a+b%26c"
        );
        assert!(!uri.contains("sap-client"));

        let with_existing_q = build_rfc_uri(
            "sap/bc/adt/discovery?format=atom",
            &[("scope".to_string(), "all".to_string())],
        );
        assert_eq!(
            with_existing_q,
            "/sap/bc/adt/discovery?format=atom&scope=all"
        );
    }

    #[test]
    fn maps_adt_exception_types_when_status_is_zero() {
        let cases = [
            ("ExceptionResourceNotFound", 404),
            ("ExceptionResourceNoAuthorization", 403),
            ("ExceptionResourceAlreadyExists", 409),
            ("ExceptionResourceLocked", 423),
            ("ExceptionBadRequest", 400),
            ("ExceptionNotSupported", 501),
            ("ExceptionConflict", 409),
            ("ExceptionSomethingElse", 500),
        ];

        for (exc_type, expected_status) in cases {
            let xml = format!(
                r#"<exc:exception xmlns:exc="http://www.sap.com/abapxml/types/communication"><type id="{exc_type}"/><message>fail</message></exc:exception>"#
            );
            assert_eq!(resolve_rfc_status(0, &xml), expected_status);
        }

        assert_eq!(resolve_rfc_status(0, "<program/>"), 200);
        assert_eq!(resolve_rfc_status(201, "<exc:exception/>"), 201);
    }

    #[test]
    fn extracts_cookies_and_assembles_stateful_headers() {
        let set_cookies = vec![
            "SAP_SESSIONID_ED1_200=abc123%3D%3D; path=/; HttpOnly; Secure".to_string(),
            "sap-usercontext=sap-client=200; path=/".to_string(),
        ];
        let cookie_hdr = extract_cookie_header(&set_cookies).unwrap();
        assert_eq!(
            cookie_hdr,
            "SAP_SESSIONID_ED1_200=abc123%3D%3D; sap-usercontext=sap-client=200"
        );

        let req = AdtRequest::put("/sap/bc/adt/programs/programs/ZTEST/source/main")
            .with_body("REPORT ztest.");
        let headers = build_rfc_request_headers(&req, Some(&cookie_hdr));
        assert!(headers
            .iter()
            .any(|(k, v)| k == "x-sap-adt-sessiontype" && v == "stateful"));
        assert!(headers
            .iter()
            .any(|(k, v)| k == "Cookie" && v == &cookie_hdr));
        assert!(headers
            .iter()
            .any(|(k, v)| k == "Content-Type" && v == "text/plain; charset=utf-8"));
    }
}
