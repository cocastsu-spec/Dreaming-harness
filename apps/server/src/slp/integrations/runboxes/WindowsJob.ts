import { Buffer } from "node:buffer";
import { windowsPowerShellPath } from "@t3tools/shared/windowsSystem";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Scope from "effect/Scope";
import * as Exit from "effect/Exit";
import * as Deferred from "effect/Deferred";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { ChildProcess, ChildProcessSpawner, CommandLine } from "effect/process";

type JobLimits = { readonly cpuUnits: number; readonly ramMiB: number; readonly pids: number };

export interface RunboxCommand {
  readonly executable: string;
  readonly argv: readonly string[];
}

type Configuration = JobLimits & {
  readonly cwd: string;
  readonly command: RunboxCommand | null;
  readonly stopPath: string;
  readonly startPath?: string;
  readonly notBefore?: number;
  readonly expiry?: number;
};

type ReadyJob = { readonly pid: number } & JobLimits;

const encodeJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
// Kept inline so the same launcher ships in bundled and source server builds.
const jobSource = String.raw`
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class SlpWindowsJob {
  const uint Limits = 0x0010 | 0x0008 | 0x0200 | 0x2000;

  [StructLayout(LayoutKind.Sequential)]
  struct BasicLimit {
    public long ProcessTime, JobTime;
    public uint Flags;
    public UIntPtr MinWorkingSet, MaxWorkingSet;
    public uint MaxProcesses;
    public UIntPtr Mask;
    public uint Priority, SchedulingClass;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct ExtendedLimit {
    public BasicLimit Basic;
    public ulong ReadOps, WriteOps, OtherOps, ReadBytes, WriteBytes, OtherBytes;
    public UIntPtr ProcessBytes, JobBytes, PeakProcessBytes, PeakJobBytes;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct Accounting {
    public long UserTime, KernelTime, PeriodUserTime, PeriodKernelTime;
    public uint PageFaults, TotalProcesses, ActiveProcesses, TerminatedProcesses;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct StartupInfo {
    public uint Size;
    public IntPtr Reserved, Desktop, Title;
    public uint X, Y, XSize, YSize, XChars, YChars, Fill, Flags;
    public ushort Show, ReservedSize;
    public IntPtr Reserved2, StdIn, StdOut, StdErr;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct ProcessInfo {
    public IntPtr Process, Thread;
    public uint Pid, ThreadId;
  }

  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern IntPtr CreateJobObject(IntPtr attributes, string name);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool SetInformationJobObject(IntPtr job, int kind, ref ExtendedLimit limit, int size);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool QueryInformationJobObject(IntPtr job, int kind, out ExtendedLimit limit, int size, IntPtr returned);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool QueryInformationJobObject(IntPtr job, int kind, out Accounting counts, int size, IntPtr returned);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool TerminateJobObject(IntPtr job, uint code);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool TerminateProcess(IntPtr process, uint code);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool GetExitCodeProcess(IntPtr process, out uint code);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern uint ResumeThread(IntPtr thread);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool CreateProcess(string application, StringBuilder commandLine, IntPtr processSecurity,
    IntPtr threadSecurity, bool inheritHandles, uint flags, IntPtr environment, string cwd,
    ref StartupInfo startup, out ProcessInfo process);

  static void Check(bool ok, string operation) {
    if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error(), operation);
  }

  static uint Active(IntPtr job) {
    Accounting counts;
    Check(QueryInformationJobObject(job, 1, out counts, Marshal.SizeOf(typeof(Accounting)), IntPtr.Zero), "read Job accounting");
    return counts.ActiveProcesses;
  }

  public static void Run(int cpus, int ramMiB, int pids, string executable, string commandLine,
    string cwd, string stopPath, string startPath, long notBefore, long expiry) {
    ulong remaining;
    using (var own = Process.GetCurrentProcess()) { remaining = unchecked((ulong)own.ProcessorAffinity.ToInt64()); }
    ulong mask = 0;
    for (int i = 0; i < cpus; i++) {
      if (remaining == 0) throw new InvalidOperationException("Requested CPU affinity cannot be enforced");
      ulong next = remaining & unchecked(0UL - remaining);
      remaining &= ~next;
      mask |= next;
    }
    var job = CreateJobObject(IntPtr.Zero, null);
    Check(job != IntPtr.Zero, "create Job");
    var process = new ProcessInfo();
    bool assigned = false;
    try {
      var requested = new ExtendedLimit();
      requested.Basic.Flags = Limits;
      requested.Basic.Mask = (UIntPtr)mask;
      requested.Basic.MaxProcesses = (uint)pids;
      requested.JobBytes = (UIntPtr)((ulong)ramMiB * 1024UL * 1024UL);
      var size = Marshal.SizeOf(typeof(ExtendedLimit));
      Check(SetInformationJobObject(job, 9, ref requested, size), "set Job limits");
      ExtendedLimit actual;
      Check(QueryInformationJobObject(job, 9, out actual, size, IntPtr.Zero), "read Job limits");
      if ((actual.Basic.Flags & Limits) != Limits || actual.Basic.Mask != requested.Basic.Mask ||
          actual.Basic.MaxProcesses != requested.Basic.MaxProcesses || actual.JobBytes != requested.JobBytes)
        throw new InvalidOperationException("Job limit readback mismatched");
      if (executable.Length != 0) {
        var startup = new StartupInfo();
        startup.Size = (uint)Marshal.SizeOf(typeof(StartupInfo));
        // Create suspended and without inherited parent handles. An assignment failure never runs target code.
        Check(CreateProcess(executable, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, false,
          0x08000004, IntPtr.Zero, cwd, ref startup, out process), "create suspended workload");
        Check(AssignProcessToJobObject(job, process.Process), "assign suspended workload");
        assigned = true;
      }
      Console.WriteLine("READY:" + process.Pid + ":" + cpus + ":" + ramMiB + ":" + pids);
      Console.Out.Flush();
      var parentLost = new ManualResetEvent(false);
      if (assigned) {
        var watcher = new Thread(() => {
          try { Console.In.Read(); } catch (IOException) { } finally { parentLost.Set(); }
        });
        watcher.IsBackground = true;
        watcher.Start();
      }
      if (assigned) {
        var permission = Stopwatch.StartNew();
        while (!File.Exists(startPath) && !File.Exists(stopPath) && !parentLost.WaitOne(0) &&
               permission.ElapsedMilliseconds < 20000)
          Thread.Sleep(10);
        long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        if (!File.Exists(startPath) || File.Exists(stopPath) || parentLost.WaitOne(0) ||
            now < notBefore || now >= expiry) {
          Check(TerminateJobObject(job, 1), "cancel suspended workload");
        } else {
          Check(ResumeThread(process.Thread) != uint.MaxValue, "resume workload");
          Console.WriteLine("STARTED:" + process.Pid);
          Console.Out.Flush();
        }
      }
      while (Active(job) != 0) {
        if (File.Exists(stopPath) || parentLost.WaitOne(0)) {
          Check(TerminateJobObject(job, 1), "terminate Job");
          var deadline = Stopwatch.StartNew();
          while (Active(job) != 0 && deadline.ElapsedMilliseconds < 5000) Thread.Sleep(20);
          if (Active(job) != 0) throw new InvalidOperationException("Job did not drain");
          break;
        }
        Thread.Sleep(20);
      }
      uint exit = 0;
      if (process.Process != IntPtr.Zero) Check(GetExitCodeProcess(process.Process, out exit), "read workload exit");
      Console.WriteLine("DRAINED:" + unchecked((int)exit));
      Console.Out.Flush();
    } finally {
      if (!assigned && process.Process != IntPtr.Zero) TerminateProcess(process.Process, 1);
      if (process.Thread != IntPtr.Zero) CloseHandle(process.Thread);
      if (process.Process != IntPtr.Zero) CloseHandle(process.Process);
      CloseHandle(job);
    }
  }
}
`;

const unavailable = () => new Error("Windows Job limit or process readback unavailable");

export const startWindowsJob = Effect.fn("SlpRunbox.startWindowsJob")(function* (
  config: Configuration,
  environment: Record<string, string>,
  beforeSpawn: Effect.Effect<void> = Effect.void,
) {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const fs = yield* FileSystem.FileSystem;
  const ownerScope = yield* Scope.Scope;
  if (
    process.platform !== "win32" ||
    ![config.cpuUnits, config.ramMiB, config.pids].every(
      (value) => Number.isSafeInteger(value) && value > 0 && value <= 0x7fffffff,
    ) ||
    (config.command !== null &&
      [config.command.executable, ...config.command.argv].some((value) => value.includes("\0")))
  ) {
    return yield* Effect.fail(unavailable());
  }
  const executable = config.command?.executable ?? "";
  const commandLine = CommandLine.join([executable, ...(config.command?.argv ?? [])], {
    format: "windows",
  });
  if (Result.isFailure(commandLine)) return yield* Effect.fail(unavailable());
  const json = yield* encodeJson({ ...config, executable, commandLine: commandLine.success });
  const payload = Buffer.from(json).toString("base64");
  const script =
    "$ErrorActionPreference='Stop'\n" +
    "$p=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('" +
    payload +
    "'))|ConvertFrom-Json\n" +
    "Add-Type -TypeDefinition @'\n" +
    jobSource +
    "\n'@\n" +
    "[SlpWindowsJob]::Run($p.cpuUnits,$p.ramMiB,$p.pids,$p.executable,$p.commandLine,$p.cwd,$p.stopPath,$p.startPath,$p.notBefore,$p.expiry)";
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  if (encoded.length > 30_000) return yield* Effect.fail(unavailable());
  const helper = yield* fs.realPath(windowsPowerShellPath(environment));
  const scope = yield* Scope.make("sequential");
  yield* Scope.addFinalizer(ownerScope, Scope.close(scope, Exit.void));
  return yield* Effect.gen(function* () {
    yield* beforeSpawn;
    const child = yield* spawner
      .spawn(
        ChildProcess.make(
          helper,
          ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded],
          {
            cwd: config.cwd,
            env: environment,
            extendEnv: false,
            stdin: "pipe",
            stdout: "pipe",
            stderr: "ignore",
          },
        ),
      )
      .pipe(Effect.provideService(Scope.Scope, scope));
    const ready = yield* Deferred.make<ReadyJob, Error>();
    const started = yield* Deferred.make<number, Error>();
    const drained = yield* Deferred.make<number, Error>();
    yield* Effect.forkIn(
      child.stdout.pipe(
        Stream.decodeText(),
        Stream.splitLines,
        Stream.runForEach((line) => {
          const fields = line.trim().split(":");
          if (fields.length === 5 && fields[0] === "READY") {
            const [, pid, cpuUnits, ramMiB, pids] = fields;
            return Deferred.succeed(ready, {
              pid: Number(pid),
              cpuUnits: Number(cpuUnits),
              ramMiB: Number(ramMiB),
              pids: Number(pids),
            });
          }
          if (
            fields.length === 2 &&
            fields[0] === "DRAINED" &&
            Number.isInteger(Number(fields[1]))
          ) {
            return Deferred.succeed(drained, Number(fields[1]));
          }
          if (fields.length === 2 && fields[0] === "STARTED") {
            return Deferred.succeed(started, Number(fields[1]));
          }
          return Effect.void;
        }),
        Effect.ensuring(
          Effect.all([
            Deferred.fail(ready, unavailable()),
            Deferred.fail(started, unavailable()),
            Deferred.fail(drained, unavailable()),
          ]),
        ),
        Effect.ignore,
      ),
      scope,
    );
    const actual = yield* Deferred.await(ready).pipe(Effect.timeout("20 seconds"));
    if (
      actual.cpuUnits !== config.cpuUnits ||
      actual.ramMiB !== config.ramMiB ||
      actual.pids !== config.pids ||
      !Number.isSafeInteger(actual.pid) ||
      (config.command === null ? actual.pid !== 0 : actual.pid <= 0)
    ) {
      return yield* Effect.fail(unavailable());
    }
    const wait = Deferred.await(drained).pipe(
      Effect.tap(() => child.exitCode.pipe(Effect.filterOrFail((code) => code === 0, unavailable))),
      Effect.ensuring(Scope.close(scope, Exit.void)),
    );
    return {
      ...actual,
      resume:
        config.startPath === undefined
          ? Effect.fail(unavailable())
          : fs.writeFileString(config.startPath, "").pipe(
              Effect.andThen(Deferred.await(started)),
              Effect.filterOrFail((pid) => pid === actual.pid, unavailable),
              Effect.timeout("5 seconds"),
            ),
      wait,
      stop: fs
        .writeFileString(config.stopPath, "")
        .pipe(Effect.andThen(wait), Effect.timeout("10 seconds")),
    };
  }).pipe(Effect.onError(() => Scope.close(scope, Exit.void)));
});
