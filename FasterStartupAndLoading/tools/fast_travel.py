"""Run with the BG3SE console Python on an offline save at either waypoint.
Needs fast_travel on. Measures the streaming wait, not the fade.
"""

import argparse
import asyncio
import json
from pathlib import Path
import re

from bg3se_console.core import AgentRuntime
from bg3se_console.mcp import SharedRuntimeSession, configure_logging

NULL_GUID = "NULL_00000000-0000-0000-0000-000000000000"
WAYPOINTS = {
    "Basilisk Gate": "hc5a9d8a0g73a0g45bdgaaa8gce37fbbd8570",
    "Lower City Central Wall": "h0a53b96eg4e61g4507gbda6gd7e3c774f946",
}

OPEN = f"(function() Osi.OpenWaypointUI(Osi.GetHostCharacter(), '', '{NULL_GUID}', 0); return true end)()"
LOG = Path(r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin\NativeMods\FasterStartupAndLoading.log")


def travel_expression(target: str) -> str:
    handle = WAYPOINTS[target]
    return f"""(function()
  _G.__ft_result = "pending"
  local targetName = {json.dumps(target)}
  local targetHandle = {json.dumps(handle)}
  Ext.UI.Defer(function()
    local ok, err = pcall(function()
      local root = Ext.UI.GetRoot()
      if root == nil then _G.__ft_result = "no-root"; return end
      local q = {{root}}; local head = 1; local seen = 0
      local mapdc = nil; local target = nil
      while head <= #q and seen < 8000 and not (mapdc and target) do
        local n = q[head]; head = head + 1; seen = seen + 1
        if n ~= nil then
          local okd, dc = pcall(function() return n.DataContext end)
          if okd and dc ~= nil then
            local okt, t = pcall(function() return dc.Type end)
            local ts = okt and tostring(t) or ""
            if ts == "ls.JournalMap" and mapdc == nil then mapdc = dc end
            if ts == "ls.VMWaypoint" and target == nil then
              local okh, h = pcall(function() return dc.Name end)
              if okh and h ~= nil then
                if h == targetHandle then target = dc end
                if target == nil then
                  local okn, nm = pcall(Ext.Loca.GetTranslatedString, h)
                  if okn and nm == targetName then target = dc end
                end
              end
            end
          end
          local okc, c = pcall(function() return n.VisualChildrenCount end)
          if okc and type(c) == "number" then
            for i = 0, c do
              local okch, ch = pcall(function() return n:VisualChild(i) end)
              if okch and ch ~= nil then q[#q + 1] = ch end
            end
          end
        end
      end
      if mapdc == nil then _G.__ft_result = "no-map"; return end
      if target == nil then _G.__ft_result = "no-target"; return end
      local cmd = mapdc.GoToWaypoint
      if cmd == nil then _G.__ft_result = "no-command"; return end
      local okc, can = pcall(function() return cmd:CanExecute(target) end)
      if not okc or not can then _G.__ft_result = "cannot-execute:" .. tostring(can); return end
      local oke, exerr = pcall(function() return cmd:Execute(target) end)
      if not oke then _G.__ft_result = "exec-error:" .. tostring(exerr); return end
      _G.__ft_result = "executed"
    end)
    if not ok then _G.__ft_result = "defer-error:" .. tostring(err) end
  end)
  return "queued"
end)()"""


async def run(args):
    configure_logging()
    session = SharedRuntimeSession(AgentRuntime)

    async def evaluate(vm, expression):
        reply = (await session.eval(vm, expression)).model_dump(mode="json")
        if reply["outcome"] != "succeeded":
            raise RuntimeError(reply.get("error"))
        result = reply["result"]
        try:
            return json.loads(result)
        except (TypeError, ValueError):
            return result

    targets = list(WAYPOINTS)
    await session.start()
    try:
        with args.log.open(encoding="utf-8") as log:
            if "fast_travel: Ok" not in log.read():
                raise RuntimeError("Fast-travel hook not installed")
            for i in range(args.rounds):
                target = targets[(targets.index(args.start) + i) % 2]
                await evaluate("server", OPEN)
                await asyncio.sleep(0.3)
                log.seek(0, 2)
                await evaluate("client", travel_expression(target))
                async with asyncio.timeout(5):
                    while (result := await evaluate("client", "tostring(_G.__ft_result)")) == "pending":
                        await asyncio.sleep(0.05)
                    if result != "executed":
                        raise RuntimeError(result)
                async with asyncio.timeout(45):
                    lines = ""
                    while not (match := re.search(r"travel: (\d+) us, reason (\d+)", lines)):
                        await asyncio.sleep(0.1)
                        lines += log.read()
                if match[2] != "0":
                    raise RuntimeError(f"Streaming did not finish normally (reason {match[2]})")
                print(f"{target}: {int(match[1]) / 1000:.1f} ms", flush=True)
                await asyncio.sleep(2)
    finally:
        await session.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--start", choices=WAYPOINTS, required=True, help="first destination")
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--log", type=Path, default=LOG)
    asyncio.run(run(parser.parse_args()))
