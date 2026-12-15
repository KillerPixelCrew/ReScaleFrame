// SPDX-License-Identifier: MIT
//! One process-wide observer in the Runtime (or the embedded runtime carrier). Windows calls
//! a VEH before SEH decides whether a fault is handled. Never consume it or replace the
//! game's unhandled-exception filter.
use super::*;
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD,
    RemoveVectoredExceptionHandler,
};

static HANDLE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
thread_local! { static WRITING: Cell<bool> = const { Cell::new(false) }; }

unsafe extern "C" {
    fn rsf_game_exception_stack(context: *const CONTEXT, pcs: *mut usize, capacity: usize)
    -> usize;
}

/// Called from the one runtime's serialized DLL_PROCESS_ATTACH.
pub fn install_native() {
    if HANDLE.load(Ordering::Acquire).is_null() {
        HANDLE.store(
            unsafe { AddVectoredExceptionHandler(1, Some(observe)) },
            Ordering::Release,
        );
    }
}

/// Called on runtime detach before its code can be unloaded.
pub fn remove_native() {
    let handler = HANDLE.swap(null_mut(), Ordering::AcqRel);
    if !handler.is_null() {
        unsafe { RemoveVectoredExceptionHandler(handler) };
    }
}

fn fatal_code(code: u32) -> bool {
    matches!(
        code,
        0xc0000005
            | 0xc0000006
            | 0xc000001d
            | 0xc0000094
            | 0xc0000096
            | 0xc00000fd
            | 0xc0000374
            | 0xc0000409
    )
}

fn format_fault(exception: &EXCEPTION_RECORD, pcs: &[usize]) -> Record {
    let mut record = Record::timestamped();
    let code = exception.ExceptionCode as u32;
    let _ = write!(
        record,
        "native first-chance exception=0x{code:08x} thread={} fault=",
        unsafe { GetCurrentThreadId() }
    );
    record.module_name(exception.ExceptionAddress as usize, true);
    if matches!(code, 0xc0000005 | 0xc0000006) && exception.NumberParameters >= 2 {
        let access = match exception.ExceptionInformation[0] {
            0 => "read",
            1 => "write",
            8 => "execute",
            _ => "unknown",
        };
        let _ = write!(
            record,
            " {access}=0x{:x}",
            exception.ExceptionInformation[1]
        );
    }
    let _ = record.write_str(" stack=");
    for (i, &pc) in pcs.iter().enumerate() {
        if i != 0 {
            let _ = record.write_str(" <- ");
        }
        record.module_name(pc, true);
    }
    record.finish()
}

unsafe extern "system" fn observe(info: *mut EXCEPTION_POINTERS) -> i32 {
    let Some(info) = (unsafe { info.as_ref() }) else {
        return 0;
    };
    let Some(fault) = (unsafe { info.ExceptionRecord.as_ref() }) else {
        return 0;
    };
    if !fatal_code(fault.ExceptionCode as u32) {
        return 0;
    }
    let error = unsafe { GetLastError() };
    if WRITING
        .try_with(|writing| writing.replace(true))
        .unwrap_or(true)
    {
        unsafe { SetLastError(error) };
        return 0;
    }
    let mut pcs = [0; 24];
    let count =
        unsafe { rsf_game_exception_stack(info.ContextRecord, pcs.as_mut_ptr(), pcs.len()) };
    let record = format_fault(fault, &pcs[..count]);
    let mut path = [0; PATH_CAPACITY];
    if let Some(path) = log_path(&mut path) {
        append(path, record.text());
    }
    unsafe {
        OutputDebugStringA(record.terminated().as_ptr());
    }
    let _ = WRITING.try_with(|writing| writing.set(false));
    unsafe { SetLastError(error) };
    0 // EXCEPTION_CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureContext;
    #[test]
    fn vectored_record_reaches_disk_and_preserves_exception_dispatch() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;
        const TEST: &str = "RSF_TEST_NATIVE_FAULT_RECORD";
        const ADDRESS: usize = 0x52_53_46;
        unsafe extern "system" fn resume_test(info: *mut EXCEPTION_POINTERS) -> i32 {
            let record = unsafe { &*(*info).ExceptionRecord };
            if record.ExceptionCode as u32 == 0xc0000005
                && record.NumberParameters == 2
                && record.ExceptionInformation[1] == ADDRESS
            {
                -1
            } else {
                0
            }
        }
        if std::env::var_os(TEST).is_some() {
            // The recorder receives a synthetic, continuable exception first. This test's
            // handler then resumes RaiseException, without faulting memory or opening WER.
            let resume = unsafe { AddVectoredExceptionHandler(1, Some(resume_test)) };
            assert!(!resume.is_null());
            install_native();
            assert!(!HANDLE.load(Ordering::Acquire).is_null());
            let args = [0, ADDRESS];
            unsafe { RaiseException(0xc0000005, 0, 2, args.as_ptr()) };
            remove_native();
            unsafe { RemoveVectoredExceptionHandler(resume) };
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let directory = exe
            .parent()
            .unwrap()
            .join(format!("rsf-native-record-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let child = std::process::Command::new(exe).arg("--exact")
            .arg("panic_record::native::tests::vectored_record_reaches_disk_and_preserves_exception_dispatch")
            .env(TEST,"1").env("LOCALAPPDATA",&directory).creation_flags(0x0800_0000).output().unwrap();
        assert!(child.status.success(), "{child:?}");
        let file = directory.join("ReScaleFrame").join("panic.log");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(
            text.contains("exception=0xc0000005")
                && text.contains("read=0x525346")
                && text.contains(".exe+0x"),
            "{text}"
        );
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(directory.join("ReScaleFrame")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn captured_context_supplies_the_fault_stack_and_access_address() {
        #[repr(align(16))]
        struct Aligned(CONTEXT);
        let mut captured: Aligned = unsafe { std::mem::zeroed() };
        let context = &mut captured.0;
        unsafe { RtlCaptureContext(context) };
        let mut pcs = [0; 24];
        let n = unsafe { rsf_game_exception_stack(context, pcs.as_mut_ptr(), pcs.len()) };
        assert!(n >= 2 && pcs[0] == context.Rip as usize);
        let mut fault: EXCEPTION_RECORD = unsafe { std::mem::zeroed() };
        fault.ExceptionCode = 0xc0000005_u32 as i32;
        fault.ExceptionAddress = pcs[0] as *mut c_void;
        fault.NumberParameters = 2;
        fault.ExceptionInformation[1] = 0x18;
        let rec = format_fault(&fault, &pcs[..n]);
        let text = std::str::from_utf8(rec.text()).unwrap();
        assert!(
            text.contains("exception=0xc0000005")
                && text.contains(".exe+0x")
                && text.contains("read=0x18 stack=")
                && text.contains(" <- "),
            "{text}"
        );
        assert!(!fatal_code(0xe06d7363));
    }
}
