//! Win32 launch support for a Windows job assigned before the candidate can run.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, PipeReader, PipeWriter},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    process::Command,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
    Globalization::{CSTR_EQUAL, CSTR_LESS_THAN, CompareStringOrdinal},
    System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        UpdateProcThreadAttribute,
    },
};

use super::invalid;

pub(super) struct LaunchedProcess {
    pub handle: OwnedHandle,
    pub pid: u32,
    pub stdin: PipeWriter,
    pub stdout: PipeReader,
}

pub(super) fn spawn(
    command: &Command,
    job: &OwnedHandle,
    stderr: &File,
) -> io::Result<LaunchedProcess> {
    let application = wide_z(command.get_program())?;
    let directory = command
        .get_current_dir()
        .ok_or_else(|| invalid("expected the candidate working directory"))?;
    let directory = wide_z(directory.as_os_str())?;
    let mut command_line = command_line(command)?;
    let environment = environment_block(command)?;

    let (child_input, stdin) = io::pipe()?;
    let (stdout, child_output) = io::pipe()?;
    let child_input = inheritable(child_input.as_raw_handle())?;
    let child_output = inheritable(child_output.as_raw_handle())?;
    let child_error = inheritable(stderr.as_raw_handle())?;
    let mut inherited = [
        child_input.as_raw_handle(),
        child_output.as_raw_handle(),
        child_error.as_raw_handle(),
    ];
    let mut jobs = [job.as_raw_handle()];
    let mut attributes = AttributeList::new(2)?;
    attributes.handles(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &mut inherited)?;
    attributes.handles(PROC_THREAD_ATTRIBUTE_JOB_LIST, &mut jobs)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0];
    startup.StartupInfo.hStdOutput = inherited[1];
    startup.StartupInfo.hStdError = inherited[2];
    startup.lpAttributeList = attributes.pointer();
    let mut process = PROCESS_INFORMATION::default();

    // SAFETY: The UTF-16 buffers are NUL-terminated, the command line is mutable, and the
    // live attribute storage and its handle arrays outlast the call. The extended startup
    // structure permits inheritance of only the three explicitly duplicated standard handles.
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Successful creation transferred ownership of these two handles to the caller.
    let handle = unsafe { OwnedHandle::from_raw_handle(process.hProcess) };
    let _thread = unsafe { OwnedHandle::from_raw_handle(process.hThread) };
    Ok(LaunchedProcess {
        handle,
        pid: process.dwProcessId,
        stdin,
        stdout,
    })
}

fn inheritable(handle: HANDLE) -> io::Result<OwnedHandle> {
    let mut duplicate = null_mut();
    // SAFETY: The caller keeps the original handle open; the current process pseudo-handle
    // is valid as both source and target, and duplicate is a writable result slot.
    if unsafe {
        let current = GetCurrentProcess();
        DuplicateHandle(
            current,
            handle,
            current,
            &mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: DuplicateHandle succeeded and transferred ownership.
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
}

struct AttributeList(Box<[usize]>);

impl AttributeList {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: A null list asks Windows for the required allocation size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0; bytes.div_ceil(size_of::<usize>())].into_boxed_slice();
        // SAFETY: The pointer-aligned storage is writable and at least bytes long.
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut bytes)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(storage))
    }

    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn handles(&mut self, attribute: u32, handles: &mut [HANDLE]) -> io::Result<()> {
        // SAFETY: The list was initialized with room for both attributes. At the only call
        // site the handle arrays outlive the list and their values are not changed.
        if unsafe {
            UpdateProcThreadAttribute(
                self.pointer(),
                0,
                attribute as usize,
                handles.as_mut_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: Only a successfully initialized list reaches Drop.
        unsafe { DeleteProcThreadAttributeList(self.pointer()) };
    }
}

fn wide_z(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut wide: Vec<_> = value.encode_wide().collect();
    if wide.contains(&0) {
        return Err(invalid("Windows launch string contains a NUL"));
    }
    wide.push(0);
    Ok(wide)
}

fn command_line(command: &Command) -> io::Result<Vec<u16>> {
    let mut encoded = Vec::new();
    for value in std::iter::once(command.get_program()).chain(command.get_args()) {
        if !encoded.is_empty() {
            encoded.push(b' ' as u16);
        }
        append_argument(&mut encoded, value)?;
    }
    encoded.push(0);
    Ok(encoded)
}

fn append_argument(output: &mut Vec<u16>, value: &OsStr) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    output.push(QUOTE);
    let mut backslashes = 0;
    for unit in value.encode_wide() {
        match unit {
            0 => return Err(invalid("Windows launch argument contains a NUL")),
            SLASH => backslashes += 1,
            _ => {
                let escaped = if unit == QUOTE {
                    backslashes * 2 + 1
                } else {
                    backslashes
                };
                output.extend(std::iter::repeat_n(SLASH, escaped));
                output.push(unit);
                backslashes = 0;
            }
        }
    }
    output.extend(std::iter::repeat_n(SLASH, backslashes * 2));
    output.push(QUOTE);
    Ok(())
}

fn environment_block(command: &Command) -> io::Result<Vec<u16>> {
    let mut variables: Vec<(Vec<u16>, OsString)> = std::env::vars_os()
        .map(|(name, value)| (name.encode_wide().collect(), value))
        .collect();
    for (name, value) in command.get_envs() {
        let name: Vec<_> = name.encode_wide().collect();
        variables
            .retain(|(existing, _)| compare_names(existing, &name) != std::cmp::Ordering::Equal);
        if let Some(value) = value {
            variables.push((name, value.to_owned()));
        }
    }
    variables.sort_by(|(left, _), (right, _)| compare_names(left, right));
    let mut block = Vec::new();
    for (name, value) in variables {
        if name.contains(&0) {
            return Err(invalid("Windows environment name contains a NUL"));
        }
        block.extend(name);
        block.push(b'=' as u16);
        block.extend(wide_z(&value)?);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn compare_names(left: &[u16], right: &[u16]) -> std::cmp::Ordering {
    // SAFETY: These slices contain the exact number of UTF-16 code units passed to Windows.
    let comparison = unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        )
    };
    match comparison {
        CSTR_EQUAL => std::cmp::Ordering::Equal,
        CSTR_LESS_THAN => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Greater,
    }
}
