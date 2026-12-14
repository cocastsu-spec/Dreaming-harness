import { userInfo } from "node:os";
import { join } from "node:path";
import { expect, it } from "vite-plus/test";

import { sameNativeCommand } from "./SlpCriterionRunner.ts";

it.runIf(process.platform === "win32")(
  "matches only the exact Codex PowerShell criterion display",
  () => {
    const shell = join(
      userInfo().homedir,
      ".cache",
      "codex-runtimes",
      "codex-primary-runtime",
      "dependencies",
      "native",
      "powershell",
      "pwsh.exe",
    );
    const expected = "$ErrorActionPreference='Stop'; Set-Location 'E:\\qa'; exit $LASTEXITCODE";
    const display =
      '"' +
      shell.replaceAll("\\", "\\\\") +
      '" -Command ' +
      String.raw`'$ErrorActionPreference='"'Stop'; Set-Location 'E:\\qa'; exit "'$LASTEXITCODE'`;
    expect(sameNativeCommand(display, expected)).toBe(true);
    expect(sameNativeCommand(display + "; exit 0", expected)).toBe(false);
    expect(sameNativeCommand(display.replace("pwsh.exe", "other.exe"), expected)).toBe(false);
    expect(sameNativeCommand(display, expected.replace("qa", "other"))).toBe(false);
  },
);
