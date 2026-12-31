#include <Windows.h>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <mutex>

static HMODULE g_module = nullptr;
static FILE* g_log = nullptr;

static void Log(const char* fmt, ...) {
    if (!g_log) return;
    va_list args;
    va_start(args, fmt);
    vfprintf(g_log, fmt, args);
    va_end(args);
    fflush(g_log);
}

static uintptr_t FileOffsetToVA(HMODULE module, uint32_t fileOffset) {
    auto* base = reinterpret_cast<const uint8_t*>(module);
    auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
    if (dos->e_magic != IMAGE_DOS_SIGNATURE) return 0;

    auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + dos->e_lfanew);
    if (nt->Signature != IMAGE_NT_SIGNATURE) return 0;

    auto* section = IMAGE_FIRST_SECTION(nt);
    for (int i = 0; i < nt->FileHeader.NumberOfSections; i++, section++) {
        uint32_t secStart = section->PointerToRawData;
        uint32_t secEnd = secStart + section->SizeOfRawData;
        if (fileOffset >= secStart && fileOffset < secEnd) {
            return reinterpret_cast<uintptr_t>(base)
                + section->VirtualAddress
                + (fileOffset - secStart);
        }
    }
    return 0;
}

static bool PatchMemory(uintptr_t addr, size_t len, const uint8_t* replacement) {
    DWORD oldProtect;
    if (!VirtualProtect(reinterpret_cast<void*>(addr), len, PAGE_READWRITE, &oldProtect))
        return false;
    memcpy(reinterpret_cast<void*>(addr), replacement, len);
    VirtualProtect(reinterpret_cast<void*>(addr), len, oldProtect, &oldProtect);
    return true;
}

struct PatchTarget {
    uint32_t fileOffset;
    size_t   length;        // bytes to overwrite
    size_t   verifyLength;  // bytes of expectedPrefix verified before patching
    const uint8_t* expectedPrefix;
    const uint8_t* replacement;
};

// Entry of the mod.io subscription-list response handler (RVA 0x38B9770).
// bg3_dx11.exe 4.69.95.620 (Patch 8): .text VA=0x1000 raw=0x600.
// Prologue: mov [rsp+20h],rbx; push rbp/rsi/rdi/r12-r15.
static const uint8_t kSyncHandlerPrefix[16] = {
    0x48, 0x89, 0x5C, 0x24, 0x20, 0x55, 0x56, 0x57,
    0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
};
static const uint8_t kReturnZero[3] = { 0x31, 0xC0, 0xC3 }; // xor eax, eax; ret

static const PatchTarget kTargets[] = {
    // Subscription-sync response handler: parses each "me/subscribed" page and
    // requests the next page. Both call sites ignore the return value, so an
    // early return drops subscription-list responses without side effects.
    // Browsing, sign-in and manual downloads are handled by other paths.
    {0x38B8D70, 3, 16, kSyncHandlerPrefix, kReturnZero},
};

static void ApplyPatches(HMODULE hExe) {
    int patched = 0;
    int failed = 0;

    for (const auto& t : kTargets) {
        uintptr_t addr = FileOffsetToVA(hExe, t.fileOffset);
        if (!addr) {
            Log("[IGMMDisabler] Failed to resolve file offset 0x%X to VA\n", t.fileOffset);
            failed++;
            continue;
        }

        if (memcmp(reinterpret_cast<void*>(addr), t.expectedPrefix, t.verifyLength) != 0) {
            Log("[IGMMDisabler] Unexpected data at 0x%X (VA=0x%llX): version mismatch?\n",
                t.fileOffset, static_cast<unsigned long long>(addr));
            failed++;
            continue;
        }

        if (PatchMemory(addr, t.length, t.replacement)) {
            Log("[IGMMDisabler] Patched %zu bytes at 0x%X\n", t.length, t.fileOffset);
            patched++;
        } else {
            Log("[IGMMDisabler] VirtualProtect failed at 0x%X\n", t.fileOffset);
            failed++;
        }
    }

    Log("[IGMMDisabler] Patched %d/%zu targets (%d failed)\n",
        patched, sizeof(kTargets) / sizeof(kTargets[0]), failed);
}

#ifdef IGMM_RE_LOGGER
// Runtime RE extension (Relogger.cpp): single-shot int3 stack capture.
void InstallRuntimeLogger();
#endif

BOOL APIENTRY DllMain(HMODULE hModule, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        g_module = hModule;
    }
    return TRUE;
}

extern "C" __declspec(dllexport) void __cdecl Init() {
    static std::once_flag once;
    std::call_once(once, [] {
        wchar_t logPath[MAX_PATH];
        DWORD len = GetModuleFileNameW(g_module, logPath, MAX_PATH);
        wchar_t* lastSlash = len && len < MAX_PATH ? wcsrchr(logPath, L'\\') : nullptr;
        if (lastSlash) {
            *(lastSlash + 1) = L'\0';
            wcscat_s(logPath, L"IGMMDisabler.log");
            g_log = _wfopen(logPath, L"w");
        }
        if (!g_log) {
            g_log = fopen("IGMMDisabler.log", "w");
        }

        HMODULE hExe = GetModuleHandleW(nullptr);
        if (!hExe) {
            Log("[IGMMDisabler] GetModuleHandleW failed\n");
            if (g_log) fclose(g_log);
            g_log = nullptr;
            return;
        }

        Log("[IGMMDisabler] Loaded, exe base=0x%llX\n",
            static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(hExe)));

        ApplyPatches(hExe);

        if (g_log) fclose(g_log);
        g_log = nullptr;

#ifdef IGMM_RE_LOGGER
        InstallRuntimeLogger();
#endif
    });
}
