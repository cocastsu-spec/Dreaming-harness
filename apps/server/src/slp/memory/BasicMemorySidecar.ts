import { McpClient, McpProtocol } from "effect/ai";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { ChildProcess } from "effect/process";

import { decodeNote, digest, failure, type MemoryBackend } from "./MemoryTypes.ts";

export class BasicMemorySidecar extends Context.Service<BasicMemorySidecar, MemoryBackend>()(
  "t3/slp/memory/BasicMemorySidecar",
) {}

export interface BasicMemoryProfile {
  readonly executable: string;
  readonly binaryDigest: string;
  readonly root: string;
}

const readbackSchema = Schema.Struct({
  file_path: Schema.String,
  content: Schema.String,
  checksum: Schema.String,
});
const parsedReadback = Schema.decodeUnknownOption(readbackSchema);
const jsonUnknown = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown));
const isRef = (value: string) => /^slp-notes\/[a-z0-9-]{1,64}\/[a-z0-9-]{1,90}\.md$/.test(value);
const unavailable = () => failure("BACKEND_UNAVAILABLE");
const localProfile = Schema.decodeUnknownEffect(
  Schema.fromJsonString(
    Schema.Struct({
      default_project: Schema.Literal("main"),
      auto_update: Schema.Literal(false),
      projects: Schema.Struct({
        main: Schema.Struct({ path: Schema.String, mode: Schema.Literal("local") }),
      }),
    }),
  ),
);

export const layerBasicMemorySidecar = (profile: BasicMemoryProfile) =>
  Layer.unwrap(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      if (!path.isAbsolute(profile.root) || !path.isAbsolute(profile.executable))
        return yield* unavailable();
      const executable = yield* fs.realPath(profile.executable);
      if (digest(yield* fs.readFile(executable)) !== profile.binaryDigest)
        return yield* unavailable();

      const exactDirectory = Effect.fn("BasicMemorySidecar.exactDirectory")(function* (
        directory: string,
      ) {
        yield* fs.makeDirectory(directory, { recursive: true, mode: 0o700 });
        if (
          path.relative(directory, yield* fs.realPath(directory)) !== "" ||
          (yield* fs.lstat(directory)).type !== "Directory"
        )
          return yield* unavailable();
        return directory;
      });
      const root = yield* exactDirectory(profile.root);
      const config = yield* exactDirectory(path.join(root, "config"));
      const notes = yield* exactDirectory(path.join(root, "notes"));
      const tmp = yield* exactDirectory(path.join(root, "tmp"));
      const home = yield* exactDirectory(path.join(root, "home"));
      const manifest = path.join(config, "config.json");
      if (!(yield* fs.exists(manifest))) {
        const initial = JSON.stringify({
          default_project: "main",
          projects: { main: { path: notes, mode: "local" } },
          auto_update: false,
          index_changes: false,
          default_search_type: "text",
        });
        yield* fs.writeFileString(manifest, initial, { flag: "wx", mode: 0o600 });
      }
      if ((yield* fs.lstat(manifest)).type !== "File") return yield* unavailable();
      const saved = yield* localProfile(yield* fs.readFileString(manifest));
      if (path.relative(notes, saved.projects.main.path) !== "") return yield* unavailable();

      const systemRoot = process.env.SystemRoot ?? process.env.SYSTEMROOT ?? process.env.WINDIR;
      const command = ChildProcess.make(
        executable,
        ["mcp", "--transport", "stdio", "--project", "main"],
        {
          cwd: root,
          extendEnv: false,
          stderr: "ignore",
          env: {
            ...(systemRoot === undefined ? {} : { SystemRoot: systemRoot, WINDIR: systemRoot }),
            HOME: home,
            USERPROFILE: home,
            APPDATA: home,
            LOCALAPPDATA: home,
            TEMP: tmp,
            TMP: tmp,
            TMPDIR: tmp,
            BASIC_MEMORY_HOME: notes,
            BASIC_MEMORY_CONFIG_DIR: config,
            BASIC_MEMORY_AUTO_UPDATE: "false",
            BASIC_MEMORY_DATABASE_BACKEND: "sqlite",
            BASIC_MEMORY_INDEX_CHANGES: "false",
            BASIC_MEMORY_DEFAULT_SEARCH_TYPE: "text",
            BASIC_MEMORY_SEMANTIC_EMBEDDING_PROVIDER: "fastembed",
            BASIC_MEMORY_RERANKER_ENABLED: "false",
            BASIC_MEMORY_LOGFIRE_ENABLED: "false",
            BASIC_MEMORY_LOGFIRE_SEND_TO_LOGFIRE: "false",
            HF_HUB_OFFLINE: "1",
            TRANSFORMERS_OFFLINE: "1",
            DO_NOT_TRACK: "1",
          },
        },
      );
      const client = McpClient.layerStdio({
        name: "T3-SLP",
        version: "1",
        command,
        protocol: McpProtocol.v2025_11_25,
        timeout: "75 seconds",
        maxMessageBytes: "1 MiB",
      });

      return Layer.effect(
        BasicMemorySidecar,
        Effect.gen(function* () {
          const session = yield* McpClient.McpClient;
          const tools = yield* session.listTools({ limits: { maxPages: 2, maxItems: 80 } });
          const readTool = tools.find((tool) => tool.name === "bm_read");
          const writeTool = tools.find((tool) => tool.name === "bm_write");
          if (!readTool || !writeTool) return yield* unavailable();

          const read: MemoryBackend["read"] = Effect.fn("BasicMemorySidecar.read")(function* (ref) {
            if (!isRef(ref)) return yield* failure("VALIDATION_ERROR");
            const reply = yield* session
              .callTool(
                {
                  tool: readTool,
                  arguments: {
                    identifier: ref,
                    project: "main",
                    include_frontmatter: true,
                    output_format: "json",
                  },
                },
                { timeout: "35 seconds" },
              )
              .pipe(Effect.mapError(unavailable));
            const text = reply.content.find((item) => item.type === "text")?.text;
            const envelope =
              reply.structuredContent ??
              (text === undefined ? undefined : Option.getOrUndefined(jsonUnknown(text)));
            if (reply.isError === true) {
              return typeof envelope === "object" &&
                envelope !== null &&
                "error" in envelope &&
                envelope.error === "NOT_FOUND"
                ? undefined
                : yield* unavailable();
            }
            const found = Option.getOrUndefined(parsedReadback(envelope));
            if (!found || found.file_path !== ref) return yield* failure("DIGEST_MISMATCH");
            const acceptedDigest = digest(found.content);
            if (found.checksum !== acceptedDigest.slice(7))
              return yield* failure("DIGEST_MISMATCH");
            // Basic Memory adds/serializes the accepted YAML. The stable body has a fixed
            // header and a JSON string payload, so padding around it cannot change its bytes.
            const note = found.content
              .replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, "")
              .replace(/^[\r\n]+|[\r\n]+$/g, "");
            if (decodeNote(note) === undefined) return yield* failure("DIGEST_MISMATCH");
            return { note, acceptedDigest };
          });

          const write: MemoryBackend["write"] = Effect.fn("BasicMemorySidecar.write")(
            function* (ref, note) {
              if (!isRef(ref) || decodeNote(note) === undefined)
                return yield* failure("VALIDATION_ERROR");
              const reply = yield* session
                .callTool(
                  {
                    tool: writeTool,
                    arguments: {
                      identifier: ref,
                      project: "main",
                      content: note,
                      overwrite: false,
                      output_format: "json",
                    },
                  },
                  { timeout: "45 seconds" },
                )
                .pipe(Effect.mapError(unavailable));
              if (reply.isError === true) return yield* unavailable();
            },
          );
          return BasicMemorySidecar.of({ read, write });
        }),
      ).pipe(
        Layer.provide(client),
        Layer.catch(() => Layer.effect(BasicMemorySidecar, Effect.fail(unavailable()))),
      );
    }).pipe(Effect.mapError(unavailable)),
  );
