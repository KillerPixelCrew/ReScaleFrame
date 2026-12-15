/* SPDX-License-Identifier: MIT */
/* The guarded host log behind rsf_game_sys::host_log, bundled into every Rust archive that uses
   it (sdk/game/build.rs). */
#include <rescaleframe/foreign_guard.h>

bool rsf_game_log_guarded(rsf_game_log_fn log, void* user, const char* message)
{
    bool returned = true;
    if (!log) return true;
    RSF_FOREIGN_TRY { log(user, message); }
    RSF_FOREIGN_CATCH { returned = false; }
    return returned;
}
#if defined(_WIN64) && (defined(_M_X64) || defined(__x86_64__))
#include <windows.h>
#include <stdint.h>

/* Walk from the exception's register context. Faulty unwind metadata or a corrupt leaf
   stack must not prevent the already collected fault PC and frames from being written. */
size_t rsf_game_exception_stack(const CONTEXT* supplied, uintptr_t* pcs, size_t capacity)
{
    volatile size_t count = 0;
    if (!supplied || !pcs || !capacity) return 0;
    RSF_FOREIGN_TRY {
        CONTEXT frame = *supplied;
        ULONG_PTR low = 0, high = 0;
        GetCurrentThreadStackLimits(&low, &high);
        while (count < capacity && frame.Rip) {
            DWORD64 base = 0, establisher = 0, previous = frame.Rsp;
            void* data = NULL;
            PRUNTIME_FUNCTION entry;
            pcs[count++] = (uintptr_t)frame.Rip;
            if (previous < low || previous >= high || high - previous < sizeof(DWORD64)) break;
            entry = RtlLookupFunctionEntry(frame.Rip, &base, NULL);
            if (entry) {
                RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, frame.Rip, entry, &frame, &data, &establisher, NULL);
            } else {
                SIZE_T bytes = 0;
                if (!ReadProcessMemory(GetCurrentProcess(), (const void*)(uintptr_t)previous,
                                       &frame.Rip, sizeof(frame.Rip), &bytes) || bytes != sizeof(frame.Rip)) break;
                frame.Rsp += sizeof(DWORD64);
            }
            if (frame.Rsp <= previous) break;
        }
    } RSF_FAULT_CATCH { /* Keep the valid prefix. */ }
    return count;
}
#endif
