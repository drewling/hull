use std::{
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
            UnregisterHotKey, VkKeyScanW,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetMessageW, IsWindow, MSG, PM_NOREMOVE, PeekMessageW,
            PostThreadMessageW, SetForegroundWindow, WM_APP, WM_HOTKEY, WM_USER,
        },
    },
};

use super::QuickEntryRequest;

const HOTKEY_ID: i32 = 1;
const SYNC_HOTKEY: u32 = WM_APP + 1;
static SERVICE: OnceLock<Result<Service, i32>> = OnceLock::new();
static SOURCE_WINDOW: AtomicUsize = AtomicUsize::new(0);

struct Service {
    thread_id: u32,
    commands: mpsc::Sender<Command>,
}

struct Command {
    chord: Option<(u32, u32)>,
    finished: mpsc::SyncSender<Result<(), i32>>,
}

pub(super) fn key_code(key: &str, _command: bool) -> Option<u32> {
    if let Some(number) = key
        .strip_prefix('f')
        .and_then(|value| value.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Some(0x70 + number - 1);
    }
    let named = match key {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" => 0x0d,
        "escape" => 0x1b,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" => 0x2d,
        "delete" => 0x2e,
        _ => {
            let mut units = key.encode_utf16();
            let unit = units.next()?;
            if units.next().is_some() {
                return None;
            }
            // SAFETY: VkKeyScanW accepts any UTF-16 unit and has no pointer arguments.
            let mapped = unsafe { VkKeyScanW(unit) };
            return (mapped != -1).then(|| u32::from(mapped.to_le_bytes()[0]));
        }
    };
    Some(named)
}

pub(super) fn register_hotkey(key: u32, portable_modifiers: u32) -> Result<(), i32> {
    use super::hotkey::{COMMAND, CONTROL, OPTION, SHIFT};
    let modifiers = [
        (COMMAND, MOD_WIN),
        (CONTROL, MOD_CONTROL),
        (OPTION, MOD_ALT),
        (SHIFT, MOD_SHIFT),
    ]
    .into_iter()
    .filter_map(|(flag, native)| (portable_modifiers & flag != 0).then_some(native))
    .fold(MOD_NOREPEAT, |held, modifier| held | modifier);
    set_hotkey(Some((key, modifiers)))
}

pub(super) fn clear_hotkey() {
    if let Err(error) = set_hotkey(None) {
        tracing::warn!(
            status = error,
            "Windows could not release the Quick Entry shortcut"
        );
    }
}

fn set_hotkey(chord: Option<(u32, u32)>) -> Result<(), i32> {
    let Some(service) = SERVICE.get() else {
        return if chord.is_none() { Ok(()) } else { Err(-1) };
    };
    let service = service.as_ref().map_err(|&error| error)?;
    let (finished, receive) = mpsc::sync_channel(1);
    service
        .commands
        .send(Command { chord, finished })
        .map_err(|_| -1)?;
    // SAFETY: the worker creates its message queue before reporting its thread ID.
    if unsafe { PostThreadMessageW(service.thread_id, SYNC_HOTKEY, 0, 0) } == 0 {
        return Err(last_error());
    }
    receive.recv().unwrap_or(Err(-1))
}

pub(super) fn remember_source() {
    // SAFETY: GetForegroundWindow returns a borrowed HWND with no cleanup obligation.
    let source = unsafe { GetForegroundWindow() };
    let _ =
        SOURCE_WINDOW.compare_exchange(0, source as usize, Ordering::Relaxed, Ordering::Relaxed);
}

pub(super) fn return_to_source() {
    let source = SOURCE_WINDOW.swap(0, Ordering::Relaxed) as HWND;
    // SAFETY: the handle came from GetForegroundWindow and IsWindow checks it is still live.
    unsafe {
        if !source.is_null() && IsWindow(source) != 0 {
            SetForegroundWindow(source);
        }
    }
}

pub(super) fn register() -> UnboundedReceiver<QuickEntryRequest> {
    let (sender, receiver) = unbounded_channel();
    if let Err(status) = SERVICE.get_or_init(|| start(sender)) {
        tracing::warn!(status, "Windows Quick Entry worker did not start");
    }
    receiver
}

fn start(requests: UnboundedSender<QuickEntryRequest>) -> Result<Service, i32> {
    let (commands, receive) = mpsc::channel();
    let (ready, thread_id) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("hull-quick-entry".into())
        .spawn(move || run_worker(requests, receive, ready))
        .map_err(|error| error.raw_os_error().unwrap_or(-1))?;
    Ok(Service {
        thread_id: thread_id.recv().map_err(|_| -1)?,
        commands,
    })
}

fn run_worker(
    requests: UnboundedSender<QuickEntryRequest>,
    commands: mpsc::Receiver<Command>,
    ready: mpsc::SyncSender<u32>,
) {
    let mut message = MSG::default();
    // SAFETY: PeekMessage creates this thread's queue and writes into a live MSG.
    unsafe {
        PeekMessageW(&mut message, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        if ready.send(GetCurrentThreadId()).is_err() {
            return;
        }
    }
    let mut current = None;
    // SAFETY: each call writes to a valid MSG and only reads this thread's queue.
    while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
        match message.message {
            SYNC_HOTKEY => {
                if let Ok(command) = commands.try_recv() {
                    let result = update_registration(&mut current, command.chord);
                    let _ = command.finished.send(result);
                }
            }
            WM_HOTKEY if message.wParam == HOTKEY_ID as usize && current.is_some() => {
                remember_source();
                if requests.send(QuickEntryRequest::default()).is_err() {
                    break;
                }
            }
            _ => {}
        }
    }
    let _ = update_registration(&mut current, None);
}

fn update_registration(
    current: &mut Option<(u32, u32)>,
    wanted: Option<(u32, u32)>,
) -> Result<(), i32> {
    if *current == wanted {
        return Ok(());
    }
    // SAFETY: the call is on the worker that owns the thread hotkey.
    if current.is_some() && unsafe { UnregisterHotKey(ptr::null_mut(), HOTKEY_ID) } == 0 {
        return Err(last_error());
    }
    let previous = current.take();
    let Some((key, modifiers)) = wanted else {
        return Ok(());
    };
    // SAFETY: a null HWND registers the chord against this worker's message queue.
    if unsafe { RegisterHotKey(ptr::null_mut(), HOTKEY_ID, modifiers, key) } != 0 {
        *current = wanted;
        return Ok(());
    }

    let error = last_error();
    if let Some((key, modifiers)) = previous {
        // SAFETY: restore the previous hotkey on the same worker if Windows still allows it.
        if unsafe { RegisterHotKey(ptr::null_mut(), HOTKEY_ID, modifiers, key) } != 0 {
            *current = previous;
        }
    }
    Err(error)
}

fn last_error() -> i32 {
    // SAFETY: GetLastError reads this thread's last error and takes no arguments.
    i32::try_from(unsafe { GetLastError() }).unwrap_or(-1)
}
