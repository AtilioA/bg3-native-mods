# Game builds tested offline

Written by `game_builds.py check` of the `rust-native-modding` skill, do not edit. A test installs the mod in a private
copy of the executable, undoes it and compares every byte. The game does not run.

- **supported:** the installed build, which the mod is developed on. The test passes.
- **experimental:** the test passes on another build, which nobody has played with the mod. "Same code" means that every
  function around the mod's addresses is the same as in the installed build. Otherwise the changed ones are listed.
- **off:** the mod does nothing there. "Partly off" lists the features that are.
- **Unknown build** is the installed executable with another timestamp: a mod that finds its code by patterns works
  there, and one that only accepts listed builds stays off.

## FasterKeyboardAndControllerUISwitching

Version 1.3.0, commit 2f32d5a, 2026-12-31

| Executable | Version (link time) | Build | Result |
|---|---|---|---|
| bg3_dx11.exe | 4.78.54.485 (6afdb17e) | installed | supported |
| bg3.exe | 4.78.54.485 (6aff07e4) | installed | supported |
| bg3_dx11.exe | 4.76.31.656 (6ab1357d) | 1625295449847783523 | experimental, same code |
| bg3.exe | 4.76.31.656 (6ab1367e) | 1625295449847783523 | experimental, same code |
| bg3_dx11.exe | 4.73.98.727 (6a21507e) | 7005275183208636774 | experimental, same code |
| bg3.exe | 4.73.98.727 (6a214f72) | 7005275183208636774 | experimental, same code |
| bg3_dx11.exe | 4.72.9.685 (69b45801) | 5407910000729874218 | experimental, changed: dependency_scan |
| bg3.exe | 4.72.9.685 (69b455b9) | 5407910000729874218 | experimental, changed: dependency_scan |
| bg3_dx11.exe | 4.71.51.330 (69825c08) | 91949249316035077 | experimental, changed: dependency_scan, rebuild 0, rebuild 1, restore_state |
| bg3.exe | 4.71.51.330 (69825ae0) | 91949249316035077 | experimental, changed: dependency_scan, rebuild 0, rebuild 1, restore_state |
| bg3_dx11.exe | 4.69.95.620 (690e51dc) | 6601274880950691662 | off |
| bg3.exe | 4.69.95.620 (690e4946) | 6601274880950691662 | off |
| bg3_dx11.exe | 4.69.46.847 (68dc0d36) | 779008707202616773 | off |
| bg3.exe | 4.69.46.847 (68dc0857) | 779008707202616773 | off |
| bg3_dx11.exe | 4.69.31.813 (68c81adc) | 2099246173540327490 | off |
| bg3.exe | 4.69.31.813 (68c8189e) | 2099246173540327490 | off |
| bg3_dx11.exe | 4.68.97.358 (68882501) | 2303718716416098654 | off |
| bg3.exe | 4.68.97.358 (6888942d) | 2303718716416098654 | off |
| bg3_dx11.exe | 4.60.72.89 (670d2d6f) | release_patch_7_hf3 | off |
| bg3.exe | 4.60.72.89 (670d2d5a) | release_patch_7_hf3 | off |
| bg3_dx11.exe | 4.50.22.896 (66128a14) | release_patch6_hf9 | off |
| bg3.exe | 4.50.22.896 (6612878b) | release_patch6_hf9 | off |
| bg3_dx11.exe | 4.78.54.485 (6afdb17f) | unknown build | experimental |
| bg3.exe | 4.78.54.485 (6aff07e5) | unknown build | experimental |

## FasterSaving

Version 0.1.0, commit c0aa8ac, 2026-12-31

| Executable | Version (link time) | Build | Result |
|---|---|---|---|
| bg3_dx11.exe | 4.78.54.485 (6afdb17e) | installed | supported |
| bg3.exe | 4.78.54.485 (6aff07e4) | installed | supported |
| bg3_dx11.exe | 4.76.31.656 (6ab1357d) | 1625295449847783523 | experimental |
| bg3.exe | 4.76.31.656 (6ab1367e) | 1625295449847783523 | experimental |
| bg3_dx11.exe | 4.73.98.727 (6a21507e) | 7005275183208636774 | experimental |
| bg3.exe | 4.73.98.727 (6a214f72) | 7005275183208636774 | experimental |
| bg3_dx11.exe | 4.72.9.685 (69b45801) | 5407910000729874218 | experimental |
| bg3.exe | 4.72.9.685 (69b455b9) | 5407910000729874218 | experimental |
| bg3_dx11.exe | 4.71.51.330 (69825c08) | 91949249316035077 | experimental |
| bg3.exe | 4.71.51.330 (69825ae0) | 91949249316035077 | experimental |
| bg3_dx11.exe | 4.69.95.620 (690e51dc) | 6601274880950691662 | off |
| bg3.exe | 4.69.95.620 (690e4946) | 6601274880950691662 | off |
| bg3_dx11.exe | 4.69.46.847 (68dc0d36) | 779008707202616773 | off |
| bg3.exe | 4.69.46.847 (68dc0857) | 779008707202616773 | off |
| bg3_dx11.exe | 4.69.31.813 (68c81adc) | 2099246173540327490 | off |
| bg3.exe | 4.69.31.813 (68c8189e) | 2099246173540327490 | off |
| bg3_dx11.exe | 4.68.97.358 (68882501) | 2303718716416098654 | off |
| bg3.exe | 4.68.97.358 (6888942d) | 2303718716416098654 | off |
| bg3_dx11.exe | 4.60.72.89 (670d2d6f) | release_patch_7_hf3 | off |
| bg3.exe | 4.60.72.89 (670d2d5a) | release_patch_7_hf3 | off |
| bg3_dx11.exe | 4.50.22.896 (66128a14) | release_patch6_hf9 | off |
| bg3.exe | 4.50.22.896 (6612878b) | release_patch6_hf9 | off |
| bg3_dx11.exe | 4.78.54.485 (6afdb17f) | unknown build | off |
| bg3.exe | 4.78.54.485 (6aff07e5) | unknown build | off |

## FasterStartupAndLoading

Version 0.3.0, commit c0aa8ac, 2026-12-31

| Executable | Version (link time) | Build | Result |
|---|---|---|---|
| bg3_dx11.exe | 4.78.54.485 (6afdb17e) | installed | supported |
| bg3.exe | 4.78.54.485 (6aff07e4) | installed | supported |
| bg3_dx11.exe | 4.76.31.656 (6ab1357d) | 1625295449847783523 | experimental, same code |
| bg3.exe | 4.76.31.656 (6ab1367e) | 1625295449847783523 | experimental, same code |
| bg3_dx11.exe | 4.73.98.727 (6a21507e) | 7005275183208636774 | experimental, same code |
| bg3.exe | 4.73.98.727 (6a214f72) | 7005275183208636774 | experimental, same code |
| bg3_dx11.exe | 4.72.9.685 (69b45801) | 5407910000729874218 | experimental, changed: honour mods, honour.load |
| bg3.exe | 4.72.9.685 (69b455b9) | 5407910000729874218 | experimental, changed: honour mods, honour.load |
| bg3_dx11.exe | 4.71.51.330 (69825c08) | 91949249316035077 | experimental, changed: honour mods, honour.load |
| bg3.exe | 4.71.51.330 (69825ae0) | 91949249316035077 | experimental, changed: honour mods, honour.load |
| bg3_dx11.exe | 4.69.95.620 (690e51dc) | 6601274880950691662 | experimental, changed: honour mods, honour.load |
| bg3.exe | 4.69.95.620 (690e4946) | 6601274880950691662 | experimental, changed: honour mods, honour.load |
| bg3_dx11.exe | 4.69.46.847 (68dc0d36) | 779008707202616773 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, streaming.prepare_running, partly off: module_overlap, honour_module |
| bg3.exe | 4.69.46.847 (68dc0857) | 779008707202616773 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, streaming.prepare_running, partly off: module_overlap, honour_module |
| bg3_dx11.exe | 4.69.31.813 (68c81adc) | 2099246173540327490 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, streaming.prepare_running, partly off: module_overlap, honour_module |
| bg3.exe | 4.69.31.813 (68c8189e) | 2099246173540327490 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, streaming.prepare_running, partly off: module_overlap, honour_module |
| bg3_dx11.exe | 4.68.97.358 (68882501) | 2303718716416098654 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, streaming.prepare_running, partly off: dlss_settings, module_overlap, honour_module |
| bg3.exe | 4.68.97.358 (6888942d) | 2303718716416098654 | experimental, changed: fade.common, fade.next, fade.player, fade.start, honour.load, module.bank_job, module.check, module.localization, module.sound, module.sound_end, nvidia, streaming.prepare_running, partly off: module_overlap, honour_module |
| bg3_dx11.exe | 4.60.72.89 (670d2d6f) | release_patch_7_hf3 | off |
| bg3.exe | 4.60.72.89 (670d2d5a) | release_patch_7_hf3 | off |
| bg3_dx11.exe | 4.50.22.896 (66128a14) | release_patch6_hf9 | off |
| bg3.exe | 4.50.22.896 (6612878b) | release_patch6_hf9 | off |
| bg3_dx11.exe | 4.78.54.485 (6afdb17f) | unknown build | experimental |
| bg3.exe | 4.78.54.485 (6aff07e5) | unknown build | experimental |

## VirtualTextureLimitFix

Version 0.1.0, commit 19d0067 with uncommitted changes, 2027-01-01

| Executable | Version (link time) | Build | Result |
|---|---|---|---|
| bg3_dx11.exe | 4.78.54.485 (6afdb17e) | installed | supported |
| bg3.exe | 4.78.54.485 (6aff07e4) | installed | supported |
| bg3_dx11.exe | 4.76.31.656 (6ab1357d) | 1625295449847783523 | experimental, same code |
| bg3.exe | 4.76.31.656 (6ab1367e) | 1625295449847783523 | experimental, same code |
| bg3_dx11.exe | 4.73.98.727 (6a21507e) | 7005275183208636774 | experimental, same code |
| bg3.exe | 4.73.98.727 (6a214f72) | 7005275183208636774 | experimental, same code |
| bg3_dx11.exe | 4.72.9.685 (69b45801) | 5407910000729874218 | experimental, same code |
| bg3.exe | 4.72.9.685 (69b455b9) | 5407910000729874218 | experimental, same code |
| bg3_dx11.exe | 4.71.51.330 (69825c08) | 91949249316035077 | experimental, same code |
| bg3.exe | 4.71.51.330 (69825ae0) | 91949249316035077 | experimental, same code |
| bg3_dx11.exe | 4.69.95.620 (690e51dc) | 6601274880950691662 | experimental, same code |
| bg3.exe | 4.69.95.620 (690e4946) | 6601274880950691662 | experimental, same code |
| bg3_dx11.exe | 4.69.46.847 (68dc0d36) | 779008707202616773 | experimental, same code |
| bg3.exe | 4.69.46.847 (68dc0857) | 779008707202616773 | experimental, same code |
| bg3_dx11.exe | 4.69.31.813 (68c81adc) | 2099246173540327490 | experimental, same code |
| bg3.exe | 4.69.31.813 (68c8189e) | 2099246173540327490 | experimental, same code |
| bg3_dx11.exe | 4.68.97.358 (68882501) | 2303718716416098654 | experimental, same code |
| bg3.exe | 4.68.97.358 (6888942d) | 2303718716416098654 | experimental, same code |
| bg3_dx11.exe | 4.60.72.89 (670d2d6f) | release_patch_7_hf3 | off |
| bg3.exe | 4.60.72.89 (670d2d5a) | release_patch_7_hf3 | off |
| bg3_dx11.exe | 4.50.22.896 (66128a14) | release_patch6_hf9 | off |
| bg3.exe | 4.50.22.896 (6612878b) | release_patch6_hf9 | off |
| bg3_dx11.exe | 4.78.54.485 (6afdb17f) | unknown build | experimental |
| bg3.exe | 4.78.54.485 (6aff07e5) | unknown build | experimental |
