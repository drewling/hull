//! Current-user-only Windows named-pipe transport for the in-app CLI.

use super::super::{CliError, Runtime};
use super::{MAX_REQUEST_BYTES, QuickEntryIntent, QuickEntryRequest, Request, Response, respond};
use hull_runtime::ProjectRuntimeContexts;
use serde_json::json;
use std::{
    ffi::c_void,
    io::ErrorKind,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, RawHandle},
    },
    path::PathBuf,
    ptr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions},
    sync::mpsc::UnboundedSender,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
    },
    Security::{
        ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
        OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_FLAG_OVERLAPPED, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
        FileAttributeTagInfo, FileIdInfo, GetFileInformationByHandleEx, OPEN_EXISTING,
        READ_CONTROL, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

const MAX_ENDPOINT_WAIT: Duration = Duration::from_millis(350);
const MAX_BUSY_WAIT: Duration = Duration::from_secs(5);
const RETRY_INTERVAL: Duration = Duration::from_millis(20);
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PATH_NOT_FOUND: i32 = 3;
const ERROR_PIPE_BUSY: i32 = 231;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct LocalAllocation(*mut c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

struct SecurityDescriptor(LocalAllocation);

/// Names one data root by filesystem identity so spelling aliases converge and separate roots do not.
/// Reparse-point roots and filesystems without FileIdInfo fail closed.
fn endpoint_name(data_dir: &std::path::Path) -> std::io::Result<String> {
    let path: Vec<u16> = data_dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let handle = OwnedHandle(handle);
    let mut attributes = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileAttributeTagInfo,
            (&mut attributes as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if attributes.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || attributes.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "CLI data root must be a non-reparse directory",
        ));
    }
    let mut identity = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileIdInfo,
            (&mut identity as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let file_id = identity
        .FileId
        .Identifier
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let user_sid = current_user_sid()?;
    Ok(format!(
        r"\\.\pipe\LOCAL\hull-{user_sid}-{:016x}-{file_id}",
        identity.VolumeSerialNumber
    ))
}

fn token_user_sid(token: HANDLE) -> std::io::Result<String> {
    let mut required = 0u32;
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut required);
    }
    if required < size_of::<TOKEN_USER>() as u32 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (required as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

fn sid_string(sid: windows_sys::Win32::Security::PSID) -> std::io::Result<String> {
    let mut wide = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let allocation = LocalAllocation(wide.cast());
    let wide = allocation.0.cast::<u16>();
    let length = unsafe { (0..).take_while(|index| *wide.add(*index) != 0).count() };
    String::from_utf16(unsafe { std::slice::from_raw_parts(wide, length) })
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "SID is not UTF-16"))
}

fn current_user_sid() -> std::io::Result<String> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = OwnedHandle(token);
    token_user_sid(token.0)
}

fn process_user_sid(pid: u32) -> std::io::Result<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let process = OwnedHandle(process);
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = OwnedHandle(token);
    token_user_sid(token.0)
}

fn owner_only_attributes() -> std::io::Result<(SecurityDescriptor, SECURITY_ATTRIBUTES)> {
    let sid = current_user_sid()?;
    let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let descriptor = SecurityDescriptor(LocalAllocation(descriptor.cast()));
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0.0.cast(),
        bInheritHandle: 0,
    };
    Ok((descriptor, attributes))
}

fn create_server(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
    let (_descriptor, mut attributes) = owner_only_attributes()?;
    let mut options = ServerOptions::new();
    options
        .access_inbound(true)
        .access_outbound(true)
        .reject_remote_clients(true)
        .first_pipe_instance(first);
    // SAFETY: attributes points to a valid SECURITY_ATTRIBUTES, and its descriptor remains alive
    // until CreateNamedPipeW copies it during this call.
    unsafe {
        options.create_with_security_attributes_raw(
            name,
            (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
}

fn verify_owner_dacl(handle: HANDLE, expected_sid: &str) -> std::io::Result<()> {
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut raw_descriptor = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut raw_descriptor,
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = LocalAllocation(raw_descriptor.cast());
    if sid_string(owner)? != expected_sid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe owner SID differs from current user",
        ));
    }
    let mut control = 0u16;
    let mut revision = 0u32;
    if unsafe { GetSecurityDescriptorControl(descriptor.0.cast(), &mut control, &mut revision) }
        == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if control & SE_DACL_PROTECTED == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe DACL is not protected",
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    if unsafe {
        GetSecurityDescriptorDacl(descriptor.0.cast(), &mut present, &mut dacl, &mut defaulted)
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if present == 0 || dacl.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe DACL is absent",
        ));
    }
    if unsafe { (*dacl).AceCount } != 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe DACL contains an unexpected ACE count",
        ));
    }
    let mut ace_ptr = ptr::null_mut();
    if unsafe { GetAce(dacl, 0, &mut ace_ptr) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
    if ace.Header.AceType != 0 || ace.Mask != FILE_ALL_ACCESS {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe DACL does not have the expected owner-only allow ACE",
        ));
    }
    let ace_sid = ptr::addr_of!(ace.SidStart).cast_mut().cast();
    if unsafe { EqualSid(ace_sid, owner) } == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "pipe DACL grants access to a different SID",
        ));
    }
    Ok(())
}

fn open_client(name: &str) -> std::io::Result<NamedPipeClient> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // Exclude FILE_APPEND_DATA / FILE_CREATE_PIPE_INSTANCE from the client access mask.
    let desired = READ_CONTROL | SYNCHRONIZE | FILE_READ_DATA | FILE_WRITE_DATA;
    let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            desired,
            0,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the handle is newly opened with FILE_FLAG_OVERLAPPED and is transferred exclusively to Tokio.
    unsafe { NamedPipeClient::from_raw_handle(handle as RawHandle) }
}

async fn open_client_with_retry(name: &str) -> Result<Option<NamedPipeClient>, CliError> {
    let started = Instant::now();
    loop {
        match open_client(name) {
            Ok(client) => return Ok(Some(client)),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
                ) =>
            {
                if started.elapsed() >= MAX_ENDPOINT_WAIT {
                    return Ok(None);
                }
            }
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                if started.elapsed() >= MAX_BUSY_WAIT {
                    return Err(CliError("the Hull app CLI pipe remained busy".into()));
                }
            }
            Err(error) => return Err(CliError(format!("connect to the Hull app: {error}"))),
        }
        tokio::time::sleep(RETRY_INTERVAL).await;
    }
}

fn verify_server(client: &NamedPipeClient) -> std::io::Result<()> {
    let handle = client.as_raw_handle() as HANDLE;
    let expected_sid = current_user_sid()?;
    let mut server_pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(handle, &mut server_pid) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if process_user_sid(server_pid)? != expected_sid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "connected CLI pipe server belongs to another user",
        ));
    }
    verify_owner_dacl(handle, &expected_sid)
}

fn verify_client(server: &NamedPipeServer) -> std::io::Result<()> {
    let handle = server.as_raw_handle() as HANDLE;
    let expected_sid = current_user_sid()?;
    let mut client_pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(handle, &mut client_pid) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if process_user_sid(client_pid)? != expected_sid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "connected CLI pipe client belongs to another user",
        ));
    }
    verify_owner_dacl(handle, &expected_sid)
}

pub(super) async fn execute_in_app(
    data_dir: &std::path::Path,
    args: &[String],
    prompt: Option<String>,
) -> Result<Option<serde_json::Value>, CliError> {
    request_in_app(data_dir, args, prompt, None).await
}

pub(super) async fn execute_quick_entry_in_app(
    data_dir: &std::path::Path,
    request: QuickEntryRequest,
) -> Result<Option<serde_json::Value>, CliError> {
    request_in_app(data_dir, &[], None, Some(request)).await
}

async fn request_in_app(
    data_dir: &std::path::Path,
    args: &[String],
    prompt: Option<String>,
    quick_entry: Option<QuickEntryRequest>,
) -> Result<Option<serde_json::Value>, CliError> {
    let Ok(name) = endpoint_name(data_dir) else {
        return Ok(None);
    };
    let Some(mut client) = open_client_with_retry(&name).await? else {
        return Ok(None);
    };
    verify_server(&client).map_err(|error| CliError(format!("verify Hull app pipe: {error}")))?;
    let cwd = std::env::current_dir()
        .map_err(|error| CliError(format!("read current directory: {error}")))?;
    let mut request = serde_json::to_vec(&Request {
        args: args.to_vec(),
        cwd,
        prompt,
        quick_entry,
    })
    .map_err(|error| super::super::json_error(&error))?;
    if request.len() + 1 > MAX_REQUEST_BYTES as usize {
        return Err(CliError(
            "CLI request exceeds the maximum request size".into(),
        ));
    }
    request.push(b'\n');
    client
        .write_all(&request)
        .await
        .map_err(|error| CliError(format!("talk to the Hull app: {error}")))?;
    // Named-pipe clients do not have a write-half close. Newline frames ordinary requests;
    // a waiting request keeps the whole connection open and cancellation closes the handle.
    let mut line = String::new();
    let mut reader = BufReader::new(client);
    reader
        .read_line(&mut line)
        .await
        .map_err(|error| CliError(format!("talk to the Hull app: {error}")))?;
    if !line.ends_with('\n') {
        return Err(CliError(
            "the Hull app closed the connection without answering".into(),
        ));
    }
    let response: Response = serde_json::from_str(&line)
        .map_err(|_| CliError("the Hull app closed the connection without answering".into()))?;
    match (response.ok, response.error) {
        (Some(value), None) => Ok(Some(value)),
        (_, error) => {
            Err(CliError(error.unwrap_or_else(|| {
                "the Hull app sent an empty answer".into()
            })))
        }
    }
}

/// Serves the running app's CLI endpoint over a current-user-only Windows named pipe.
///
/// # Errors
/// Returns an error if the endpoint cannot be opened or its listener fails.
pub async fn serve_cli(
    runtime: Runtime,
    contexts: Arc<ProjectRuntimeContexts>,
    data_dir: PathBuf,
    cancellation: CancellationToken,
) -> std::io::Result<()> {
    serve(runtime, contexts, data_dir, cancellation, None).await
}

/// Serves CLI commands and forwards Quick Entry requests to the Windows app UI.
///
/// # Errors
/// Returns an error if the endpoint cannot be opened or its listener fails.
pub async fn serve_cli_with_quick_entry(
    runtime: Runtime,
    contexts: Arc<ProjectRuntimeContexts>,
    data_dir: PathBuf,
    cancellation: CancellationToken,
    quick_entry: UnboundedSender<QuickEntryIntent>,
) -> std::io::Result<()> {
    serve(runtime, contexts, data_dir, cancellation, Some(quick_entry)).await
}

async fn serve(
    runtime: Runtime,
    contexts: Arc<ProjectRuntimeContexts>,
    data_dir: PathBuf,
    cancellation: CancellationToken,
    quick_entry: Option<UnboundedSender<QuickEntryIntent>>,
) -> std::io::Result<()> {
    let name = endpoint_name(&data_dir)?;
    let mut listener = create_server(&name, true)?;
    let connections = TaskTracker::new();
    let cancellation = cancellation.child_token();
    let mut listener_error = None;
    loop {
        let connected = tokio::select! {
            () = cancellation.cancelled() => break,
            result = listener.connect() => result,
        };
        if let Err(error) = connected {
            listener_error = Some(error);
            break;
        }
        // Create the next instance while the first connected handle is still owned, so there is
        // no interval in which another process can claim the pipe name after first-instance lock.
        let next_listener = match create_server(&name, false) {
            Ok(server) => server,
            Err(error) => {
                listener_error = Some(error);
                break;
            }
        };
        let connected = std::mem::replace(&mut listener, next_listener);
        let (runtime, contexts, data_dir, cancellation, quick_entry) = (
            runtime.clone(),
            contexts.clone(),
            data_dir.clone(),
            cancellation.clone(),
            quick_entry.clone(),
        );
        connections.spawn(async move {
            if let Err(error) = handle_client(
                connected,
                &runtime,
                &contexts,
                &data_dir,
                cancellation,
                quick_entry.as_ref(),
            )
            .await
            {
                tracing::warn!(%error, "CLI pipe connection failed");
            }
        });
    }
    drop(listener);
    cancellation.cancel();
    connections.close();
    connections.wait().await;
    if let Some(error) = listener_error {
        return Err(error);
    }
    Ok(())
}

async fn handle_client(
    server: NamedPipeServer,
    runtime: &Runtime,
    contexts: &ProjectRuntimeContexts,
    data_dir: &std::path::Path,
    cancellation: CancellationToken,
    quick_entry: Option<&UnboundedSender<QuickEntryIntent>>,
) -> std::io::Result<()> {
    verify_client(&server)?;
    let (read, mut write) = tokio::io::split(server);
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST_BYTES));
    tokio::select! {
        () = cancellation.cancelled() => return Err(std::io::Error::new(ErrorKind::ConnectionAborted, "CLI server is shutting down")),
        result = reader.read_line(&mut line) => { let _ = result?; }
    }
    if !line.ends_with('\n') {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "incomplete CLI request",
        ));
    }
    let read = reader.into_inner().into_inner();
    let response = respond(
        &line,
        read,
        runtime,
        contexts,
        data_dir,
        cancellation.clone(),
        quick_entry,
    )
    .await;
    let response = match response {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.to_string() }),
    };
    tokio::select! {
        () = cancellation.cancelled() => Err(std::io::Error::new(ErrorKind::ConnectionAborted, "CLI server is shutting down")),
        result = async {
            write.write_all(response.to_string().as_bytes()).await?;
            write.write_all(b"\n").await?;
            write.shutdown().await
        } => result,
    }
}

#[cfg(test)]
mod tests;
