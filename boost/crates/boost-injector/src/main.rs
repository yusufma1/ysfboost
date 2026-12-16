//! Inject `boost_hook.dll` into a running game process (step 13, optional).
//!
//! Usage: `boost-injector <pid | process.exe> [path\to\boost_hook.dll]`.
//! Uses the classic `VirtualAllocEx` + `WriteProcessMemory` + `CreateRemoteThread(LoadLibraryW)`
//! technique. Only use on single-player / non-anti-cheat titles.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Resolve a process basename to a PID via a toolhelp snapshot.
fn find_pid_by_name(name: &str) -> Result<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) }.is_ok();
    while ok {
        let exe = String::from_utf16_lossy(
            &entry.szExeFile[..entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len())],
        );
        if exe.eq_ignore_ascii_case(name) {
            found = Some(entry.th32ProcessID);
            break;
        }
        ok = unsafe { Process32NextW(snap, &mut entry) }.is_ok();
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    found.with_context(|| format!("process '{name}' not found"))
}

fn resolve_load_library() -> Result<usize> {
    let kernel = unsafe { GetModuleHandleW(PCWSTR(wide("kernel32.dll").as_ptr()))? };
    let proc = unsafe { GetProcAddress(kernel, windows::core::s!("LoadLibraryW")) }
        .context("GetProcAddress(LoadLibraryW)")?;
    Ok(proc as usize)
}

pub fn inject(pid: u32, dll: &PathBuf) -> Result<()> {
    let dll_abs = std::fs::canonicalize(dll)
        .with_context(|| format!("resolving DLL path {}", dll.display()))?;
    if !dll_abs.is_file() {
        bail!("DLL not found: {}", dll_abs.display());
    }
    let dll_str = dll_abs.to_string_lossy();
    let dll_wide = wide(&dll_str);
    let bytes = dll_wide.len() * 2;

    let access = PROCESS_CREATE_THREAD
        | PROCESS_QUERY_INFORMATION
        | PROCESS_VM_OPERATION
        | PROCESS_VM_WRITE
        | PROCESS_VM_READ;
    let process = unsafe { OpenProcess(access, false, pid) }
        .with_context(|| format!("OpenProcess({pid}) (need same-elevation or admin)"))?;

    let remote_mem = unsafe {
        VirtualAllocEx(
            process,
            None,
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if remote_mem.is_null() {
        unsafe {
            let _ = CloseHandle(process);
        }
        bail!("VirtualAllocEx failed");
    }

    let result = (|| -> Result<()> {
        let mut written = 0usize;
        unsafe {
            WriteProcessMemory(
                process,
                remote_mem,
                dll_wide.as_ptr() as *const _,
                bytes,
                Some(&mut written),
            )
        }
        .context("WriteProcessMemory")?;
        if written != bytes {
            bail!("WriteProcessMemory wrote {written} of {bytes} bytes");
        }
        let load_library = resolve_load_library()?;
        let start: windows::Win32::System::Threading::LPTHREAD_START_ROUTINE =
            unsafe { std::mem::transmute(load_library) };
        let thread = unsafe {
            CreateRemoteThread(
                process,
                None,
                0,
                start,
                Some(remote_mem as *const _),
                0,
                None,
            )
        }
        .context("CreateRemoteThread(LoadLibraryW)")?;
        let wait = unsafe { WaitForSingleObject(thread, 10_000) };
        let mut exit_code = 0u32;
        unsafe {
            let _ = GetExitCodeThread(thread, &mut exit_code);
            let _ = CloseHandle(thread);
        }
        if wait != WAIT_OBJECT_0 {
            bail!("remote LoadLibraryW thread timed out");
        }
        if exit_code == 0 {
            bail!(
                "remote LoadLibraryW returned NULL (architecture mismatch or missing dependency?)"
            );
        }
        tracing::info!(pid, dll = %dll_str, module_base = format!("{exit_code:#x}"), "injected boost-hook");
        Ok(())
    })();

    unsafe {
        let _ = VirtualFreeEx(process, remote_mem, 0, MEM_RELEASE);
        let _ = CloseHandle(process);
    }
    result
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!("usage: boost-injector <pid | process.exe> [path\\to\\boost_hook.dll]");
        println!(
            "Only use on single-player titles without anti-cheat (EAC/BattlEye/Vanguard/VAC)."
        );
        return Ok(());
    }
    let pid = match args[0].parse::<u32>() {
        Ok(pid) => pid,
        Err(_) => find_pid_by_name(&args[0])?,
    };
    let dll = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        let exe = std::env::current_exe()?;
        exe.parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("boost_hook.dll")
    };
    inject(pid, &dll)
}
