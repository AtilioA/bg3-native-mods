#include <Windows.h>
#include <cstdint>
#include <cstdio>
#include <cstring>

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

static bool PatchMemory(uintptr_t addr, size_t len) {
    DWORD oldProtect;
    if (!VirtualProtect(reinterpret_cast<void*>(addr), len, PAGE_READWRITE, &oldProtect))
        return false;
    memset(reinterpret_cast<void*>(addr), 0, len);
    VirtualProtect(reinterpret_cast<void*>(addr), len, oldProtect, &oldProtect);
    return true;
}

struct PatchTarget {
    uint32_t fileOffset;
    size_t   length;
    const char* expectedPrefix;
};

static const PatchTarget kTargets[] = {
    // Mod.io HTTP header (sent with every API request)
    {0x5882758, 16, "X-Modio-Platform"},
    // Mod.io API endpoints + keys (game IDs 6238 and 6715)
    {0x5882C38, 29, "https://g-6238.modapi.io/v1/"},
    {0x5882C58, 33, "REDACTED________________________"},
    {0x5882C80, 29, "https://g-6715.modapi.io/v1/"},
    {0x5882CA0, 33, "REDACTED________________________"},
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

        if (memcmp(reinterpret_cast<void*>(addr), t.expectedPrefix, t.length) != 0) {
            Log("[IGMMDisabler] Unexpected data at 0x%X (VA=0x%llX): version mismatch?\n",
                t.fileOffset, static_cast<unsigned long long>(addr));
            failed++;
            continue;
        }

        if (PatchMemory(addr, t.length)) {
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
        DisableThreadLibraryCalls(hModule);

        wchar_t logPath[MAX_PATH];
        GetModuleFileNameW(hModule, logPath, MAX_PATH);
        wchar_t* lastSlash = wcsrchr(logPath, L'\\');
        if (lastSlash) {
            *(lastSlash + 1) = L'\0';
            wcscat_s(logPath, L"IGMMDisabler.log");
        }
        g_log = _wfopen(logPath, L"w");
        if (!g_log) {
            g_log = fopen("IGMMDisabler.log", "w");
        }

        HMODULE hExe = GetModuleHandleW(nullptr);
        if (!hExe) {
            Log("[IGMMDisabler] GetModuleHandleW failed\n");
            if (g_log) fclose(g_log);
            return TRUE;
        }

        Log("[IGMMDisabler] Loaded, exe base=0x%llX\n",
            static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(hExe)));

        ApplyPatches(hExe);

        if (g_log) fclose(g_log);
        g_log = nullptr;

#ifdef IGMM_RE_LOGGER
        InstallRuntimeLogger();
#endif
    }
    return TRUE;
}