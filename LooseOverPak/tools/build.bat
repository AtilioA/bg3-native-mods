@echo off
cd /d "%~dp0.."
cl /nologo /O2 /MT /LD /EHsc LooseOverPak.cpp /link /OUT:LooseOverPak.dll
