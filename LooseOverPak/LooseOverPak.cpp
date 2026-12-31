// BG3 native mod: let loose Data\Mods\<X> files override a pak that contains the same module.
// The module scanner masks a module folder when both the pak and Data\Mods\<X> have meta.lsx; masked folders never read loose files.
// This patch turns the scanner's "skip masking" branch into an unconditional jump, so no folder is masked.
#include <windows.h>
#include <cstdio>
#include <cstring>
#include <mutex>

static HINSTANCE gInstance = nullptr;
static wchar_t gLogPath[MAX_PATH];

static void Log(const char* msg)
{
    FILE* f = _wfopen(gLogPath, L"w");
    if (!f) return;
    fputs(msg, f);
    fputc('\n', f);
    fclose(f);
}

static IMAGE_SECTION_HEADER* FindSection(IMAGE_NT_HEADERS* nt, const char* name)
{
    auto section = IMAGE_FIRST_SECTION(nt);
    for (WORD i = 0; i < nt->FileHeader.NumberOfSections; i++, section++)
        if (strncmp(reinterpret_cast<char*>(section->Name), name, IMAGE_SIZEOF_SHORT_NAME) == 0) return section;
    return nullptr;
}

// Finds the scanner through its "meta.lsx" reference, then the one "cmp byte [reg+40h],0; jne rel32" in that function.
static BYTE* FindJne(BYTE* exe, IMAGE_NT_HEADERS* nt, int& matches)
{
    auto text = FindSection(nt, ".text");
    auto rdata = FindSection(nt, ".rdata");
    if (!text || !rdata) return nullptr;

    static const char kMeta[] = "\0meta.lsx";  // includes both null terminators
    BYTE* rdataStart = exe + rdata->VirtualAddress;
    BYTE* metaString = nullptr;
    for (size_t pos = 0; pos + sizeof(kMeta) <= rdata->Misc.VirtualSize; pos++) {
        if (memcmp(rdataStart + pos, kMeta, sizeof(kMeta)) == 0) {
            metaString = rdataStart + pos + 1;
            break;
        }
    }
    if (!metaString) return nullptr;

    BYTE* textStart = exe + text->VirtualAddress;
    BYTE* match = nullptr;
    DWORD lastFunction = 0;
    for (size_t pos = 0; pos + 7 <= text->Misc.VirtualSize; pos++) {
        // lea r64, [rip+disp32]
        BYTE* p = textStart + pos;
        if ((p[0] != 0x48 && p[0] != 0x4c) || p[1] != 0x8d || (p[2] & 0xc7) != 0x05) continue;
        if (p + 7 + *reinterpret_cast<INT32*>(p + 3) != metaString) continue;

        DWORD64 imageBase;
        auto function = RtlLookupFunctionEntry(reinterpret_cast<DWORD64>(p), &imageBase, nullptr);
        if (!function || function->BeginAddress == lastFunction) continue;
        lastFunction = function->BeginAddress;
        for (BYTE* q = exe + function->BeginAddress; q + 6 <= exe + function->EndAddress; q++) {
            if (q[0] == 0x80 && (q[1] & 0xf8) == 0x78 && q[2] == 0x40 && q[3] == 0x00 && q[4] == 0x0f && q[5] == 0x85) {
                match = q + 4;
                matches++;
            }
        }
    }
    return match;
}

static void Patch()
{
    auto exe = reinterpret_cast<BYTE*>(GetModuleHandleW(nullptr));
    auto nt = reinterpret_cast<IMAGE_NT_HEADERS*>(exe + reinterpret_cast<IMAGE_DOS_HEADER*>(exe)->e_lfanew);
    int matches = 0;
    BYTE* jne = FindJne(exe, nt, matches);

    char msg[128];
    if (matches != 1) {
        sprintf_s(msg, "LooseOverPak: expected 1 match, found %d; not patched", matches);
        Log(msg);
        return;
    }

    // jne rel32 (0f 85 xx xx xx xx) -> nop; jmp rel32 (90 e9 xx xx xx xx); the jump target is unchanged.
    DWORD oldProtect;
    VirtualProtect(jne, 2, PAGE_EXECUTE_READWRITE, &oldProtect);
    jne[0] = 0x90;
    jne[1] = 0xe9;
    VirtualProtect(jne, 2, oldProtect, &oldProtect);
    FlushInstructionCache(GetCurrentProcess(), jne, 2);

    sprintf_s(msg, "LooseOverPak: patched at exe+0x%llx", static_cast<unsigned long long>(jne - exe));
    Log(msg);
}

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID)
{
    if (reason == DLL_PROCESS_ATTACH) {
        gInstance = instance;
    }
    return TRUE;
}

extern "C" __declspec(dllexport) void __cdecl Init()
{
    static std::once_flag once;
    std::call_once(once, [] {
        DWORD len = GetModuleFileNameW(gInstance, gLogPath, MAX_PATH);
        if (len < 4 || len >= MAX_PATH) return;
        wcscpy_s(gLogPath + len - 4, MAX_PATH - len + 4, L".log");
        Patch();
    });
}
