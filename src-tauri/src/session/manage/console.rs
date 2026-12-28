//! A program in a Windows pseudoconsole, which turns what it shows into terminal output.

use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::mpsc as std_mpsc,
};

use tokio::sync::{mpsc, oneshot};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON},
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
            InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        },
    },
};

use crate::session::Screen;

/// How long a program gets to close by itself.
const CLOSING: u32 = 3000;

fn size(screen: &Screen) -> COORD {
    let fit = |n: u16| n.clamp(1, i16::MAX as u16) as i16;
    COORD {
        X: fit(screen.width),
        Y: fit(screen.height),
    }
}

fn check(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}

pub struct Console {
    pseudo: HPCON,
    process: OwnedHandle,
    pub id: u32,
    /// Ends when the console is closed, not when the program ends.
    pub output: mpsc::Receiver<Vec<u8>>,
    input: std_mpsc::Sender<Vec<u8>>,
    pub exited: oneshot::Receiver<u32>,
}

impl Console {
    /// `command` is a whole command line, already quoted.
    pub fn start(command: &str, screen: &Screen) -> io::Result<Self> {
        let (their_input, our_input) = io::pipe()?;
        let (our_output, their_output) = io::pipe()?;
        let mut pseudo: HPCON = 0;
        // SAFETY: the handles are open, and the console makes copies of them.
        check(unsafe {
            CreatePseudoConsole(
                size(screen),
                their_input.as_raw_handle() as HANDLE,
                their_output.as_raw_handle() as HANDLE,
                0,
                &mut pseudo,
            )
        })?;
        drop((their_input, their_output));
        let process = match spawn(command, pseudo) {
            Ok(process) => process,
            Err(e) => {
                // SAFETY: nothing else uses it.
                unsafe { ClosePseudoConsole(pseudo) };
                return Err(e);
            }
        };

        let (sender, output) = mpsc::channel(4);
        let mut reader = our_output;
        std::thread::spawn(move || {
            let mut buffer = vec![0u8; 16 * 1024];
            while let Ok(n @ 1..) = reader.read(&mut buffer) {
                // Read on even if nobody listens: closing a console waits for its output to go.
                let _ = sender.blocking_send(buffer[..n].to_vec());
            }
        });
        // A program that doesn't read must not hold up anything else.
        let (input, typed) = std_mpsc::channel::<Vec<u8>>();
        let mut writer = our_input;
        std::thread::spawn(move || {
            while let Ok(data) = typed.recv() {
                if writer.write_all(&data).is_err() {
                    break;
                }
            }
        });
        let (ended, exited) = oneshot::channel();
        let (process, id) = process;
        let waiting = File::from(process.try_clone()?);
        std::thread::spawn(move || {
            let mut code = 0;
            // SAFETY: `waiting` keeps the handle open.
            unsafe {
                WaitForSingleObject(waiting.as_raw_handle() as HANDLE, INFINITE);
                GetExitCodeProcess(waiting.as_raw_handle() as HANDLE, &mut code);
            }
            let _ = ended.send(code);
        });
        Ok(Self {
            pseudo,
            process,
            id,
            output,
            input,
            exited,
        })
    }

    pub fn write(&self, data: Vec<u8>) {
        let _ = self.input.send(data);
    }

    pub fn resize(&self, screen: &Screen) {
        // SAFETY: open until this is dropped.
        unsafe { ResizePseudoConsole(self.pseudo, size(screen)) };
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let pseudo = self.pseudo;
        let process = self.process.try_clone();
        // Can take a moment, and the programs in it are told to close first.
        std::thread::spawn(move || {
            // SAFETY: nothing uses it any more, and `process` keeps its handle open.
            unsafe {
                ClosePseudoConsole(pseudo);
                if let Ok(process) = process {
                    let handle = process.as_raw_handle() as HANDLE;
                    if WaitForSingleObject(handle, CLOSING) != 0 {
                        TerminateProcess(handle, 1);
                    }
                }
            }
        });
    }
}

fn spawn(command: &str, pseudo: HPCON) -> io::Result<(OwnedHandle, u32)> {
    let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let mut length = 0usize;
    // SAFETY: asks only for the size. Aligned as the list needs by using u64.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut length) };
    let mut list = vec![0u64; length.div_ceil(8)];
    let list = list.as_mut_ptr().cast();
    // SAFETY: the list has the size asked for, and everything lives until the process is made.
    unsafe {
        if InitializeProcThreadAttributeList(list, 1, 0, &mut length) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut startup: STARTUPINFOEXW = std::mem::zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Otherwise it could take this app's own output for its own.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = list;
        let mut made: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            pseudo as *const _,
            size_of::<HPCON>(),
            null_mut(),
            null_mut(),
        ) != 0
            && CreateProcessW(
                null(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                null(),
                std::env::home_dir()
                    .map(|dir| {
                        use std::os::windows::ffi::OsStrExt;
                        dir.as_os_str()
                            .encode_wide()
                            .chain([0])
                            .collect::<Vec<u16>>()
                    })
                    .as_ref()
                    .map_or(null(), |dir| dir.as_ptr()),
                &startup.StartupInfo,
                &mut made,
            ) != 0;
        let error = io::Error::last_os_error();
        DeleteProcThreadAttributeList(list);
        if !ok {
            return Err(error);
        }
        drop(OwnedHandle::from_raw_handle(made.hThread as _));
        Ok((
            OwnedHandle::from_raw_handle(made.hProcess as _),
            made.dwProcessId,
        ))
    }
}
