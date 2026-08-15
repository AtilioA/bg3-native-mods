// Runtime RE stack logger — optional extension, compiled only when
// IGMM_RE_LOGGER=ON. Single-shot int3 probes capture the native call stack
// at chosen RVAs; results go to IGMMDisabler_RE.log next to the exe.
//
// Mechanism: VEH is registered first, then byte 0 of each probe is patched
// with 0xCC. The handler restores the original byte, rewinds RIP, logs the
// RSP return-address chain, and continues. Safe against concurrent hits:
// every hit at a probe address is restored and rewound; only the first is
// logged. Probes whose first byte does not match the expected value are
// not armed (version drift guard).

#ifdef IGMM_RE_LOGGER

#include <Windows.h>
#include <cstdint>
#include <cstdio>

namespace {

struct Probe {
    uint32_t rva;
    uint8_t expectedFirstByte; // prologue opcode at this RVA
    uint16_t maxHits;          // re-arm until this many captures (1 = single shot)
    const char* what;
    uintptr_t addr;
    uint8_t original;
    uint16_t hits;
    bool armed;
};

// Probe targets (RVAs verified for bg3_dx11.exe 4.73.98.727):
//  0x38B94C0  mod.io GetSubscribedMods request wrapper (multi-shot:
//             every subscriber fetch = real caller stack)
//  0x2EDE0    query-spec holder: OneFrameComponent<ExternalModValidationFinished>
//  0x2EF30    query-spec holder: ValidationSingletonComponent spec record
//  0x2EC90    query-spec holder: UncheckedComponent<...> record
Probe g_probes[] = {
    {0x38B94C0, 0x40, 12, "modio GetSubscribedMods wrapper", 0, 0, 0, false},
    {0x2EDE0, 0x48, 3, "OneFrameComponent<EMVF> spec holder", 0, 0, 0, false},
    {0x2EF30, 0x48, 3, "ValidationSingleton spec holder", 0, 0, 0, false},
    {0x2EC90, 0x48, 3, "UncheckedComponent spec holder", 0, 0, 0, false},
};

FILE* g_relog = nullptr;
CRITICAL_SECTION g_relogLock;

void ReLog(const char* fmt, ...) {
    if (!g_relog) return;
    va_list args;
    va_start(args, fmt);
    EnterCriticalSection(&g_relogLock);
    vfprintf(g_relog, fmt, args);
    fflush(g_relog);
    LeaveCriticalSection(&g_relogLock);
    va_end(args);
}

bool WriteByte(uintptr_t addr, uint8_t value) {
    DWORD oldProtect = 0;
    if (!VirtualProtect(reinterpret_cast<void*>(addr), 1, PAGE_EXECUTE_READWRITE, &oldProtect))
        return false;
    *reinterpret_cast<uint8_t*>(addr) = value;
    VirtualProtect(reinterpret_cast<void*>(addr), 1, oldProtect, &oldProtect);
    return true;
}

bool ReadableQword(uintptr_t addr, uint64_t* out) {
    MEMORY_BASIC_INFORMATION mbi = {};
    if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) != sizeof(mbi))
        return false;
    if (mbi.State != MEM_COMMIT)
        return false;
    *out = *reinterpret_cast<uint64_t*>(addr);
    return true;
}

void LogCapture(Probe& p, CONTEXT* ctx) {
    ReLog("[RELOG] CAPTURE#%u probe=0x%X (%s) tick=%llu rsp=0x%llX rbp=0x%llX\n",
          p.hits, p.rva, p.what,
          static_cast<unsigned long long>(GetTickCount64()),
          static_cast<unsigned long long>(ctx->Rsp),
          static_cast<unsigned long long>(ctx->Rbp));
    for (int i = 0; i < 16; i++) {
        uint64_t v = 0;
        uintptr_t slot = ctx->Rsp + static_cast<uintptr_t>(i) * 8;
        if (!ReadableQword(slot, &v)) {
            ReLog("[RELOG]   [rsp+0x%02X] = <unmapped>\n", i * 8);
            continue;
        }
        ReLog("[RELOG]   [rsp+0x%02X] = 0x%016llX\n", i * 8, static_cast<unsigned long long>(v));
    }
}

LONG WINAPI ProbeHandler(PEXCEPTION_POINTERS ep) {
    const uint32_t code = ep->ExceptionRecord->ExceptionCode;
    const uintptr_t rip = ep->ContextRecord->Rip;
    if (code == STATUS_BREAKPOINT) {
        ReLog("[RELOG] VEH hit code=%08X rip=0x%llX\n",
              code, static_cast<unsigned long long>(rip));
    }
    if (code != STATUS_BREAKPOINT)
        return EXCEPTION_CONTINUE_SEARCH;
    for (Probe& p : g_probes) {
        // int3 normally reports RIP = addr+1; accept addr as well.
        if (p.armed && (rip == p.addr + 1 || rip == p.addr)) {
            WriteByte(p.addr, p.original);
            ep->ContextRecord->Rip = p.addr; // re-execute the original instruction
            p.hits++;
            LogCapture(p, ep->ContextRecord);
            if (p.hits < p.maxHits) {
                WriteByte(p.addr, 0xCC); // re-arm for the next caller
            } else {
                p.armed = false;
            }
            return EXCEPTION_CONTINUE_EXECUTION;
        }
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

} // namespace

void InstallRuntimeLogger() {
    InitializeCriticalSection(&g_relogLock);

    wchar_t logPath[MAX_PATH];
    wchar_t exeDir[MAX_PATH];
    GetModuleFileNameW(nullptr, exeDir, MAX_PATH);
    wchar_t* slash = wcsrchr(exeDir, L'\\');
    if (slash) *(slash + 1) = L'\0';
    swprintf_s(logPath, L"%sIGMMDisabler_RE.log", exeDir);
    g_relog = _wfopen(logPath, L"w");
    if (!g_relog) return;

    const uintptr_t base = reinterpret_cast<uintptr_t>(GetModuleHandleW(nullptr));
    ReLog("[RELOG] installed base=0x%llX\n", static_cast<unsigned long long>(base));

    // Register the handler BEFORE patching any byte.
    void* veh = AddVectoredExceptionHandler(1, ProbeHandler);
    ReLog("[RELOG] veh=0x%llX\n", reinterpret_cast<unsigned long long>(veh));
    if (!veh) {
        ReLog("[RELOG] ERROR VEH registration failed; probes NOT armed\n");
        return;
    }

    int armed = 0;
    for (Probe& p : g_probes) {
        p.addr = base + p.rva;
        uint8_t first = *reinterpret_cast<uint8_t*>(p.addr);
        if (first != p.expectedFirstByte) {
            ReLog("[RELOG] SKIP probe 0x%X: first byte 0x%02X != 0x%02X (version drift)\n",
                  p.rva, first, p.expectedFirstByte);
            continue;
        }
        p.original = first;
        if (WriteByte(p.addr, 0xCC)) {
            p.armed = true;
            armed++;
        } else {
            ReLog("[RELOG] ERROR arm failed at 0x%X\n", p.rva);
        }
    }

    ReLog("[RELOG] armed %d/%d probes\n", armed,
          static_cast<int>(sizeof(g_probes) / sizeof(g_probes[0])));
}

#endif // IGMM_RE_LOGGER
