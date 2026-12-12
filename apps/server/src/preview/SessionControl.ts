import { PreviewAutomationControlReason } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

export class BrowserControlInterrupted extends Schema.TaggedError<BrowserControlInterrupted>()(
  "BrowserControlInterrupted",
  {
    message: Schema.String.pipe(
      Schema.withConstructorDefault(
        Effect.succeed("Browser control changed. Refresh the snapshot before trying again."),
      ),
    ),
    reason: PreviewAutomationControlReason.pipe(
      Schema.withConstructorDefault(Effect.succeed("interrupted" as const)),
    ),
  },
) {}

const settle = (work: Promise<unknown>) =>
  work.then(
    () => undefined,
    () => undefined,
  );

export interface PersistentBrowserControlState {
  readonly generation: number;
  readonly humanSessionId: string | null;
}

interface PersistentBrowserControl {
  readonly initial: PersistentBrowserControlState;
  readonly persist: (
    previous: PersistentBrowserControlState,
    next: PersistentBrowserControlState,
  ) => Promise<boolean>;
}

/** Reserves control immediately, but drains running work before the new owner can act. */
export class SessionControl {
  readonly agentId: string | null;
  private readonly onGenerationChange: () => void;
  private readonly persistent: PersistentBrowserControl | undefined;
  private tail: Promise<unknown> = Promise.resolve();
  private latestHuman: {
    entry: { viewerId: string; key: string; input: unknown; run: (input: never) => Promise<void> };
    result: Promise<void>;
  } | null = null;
  private pending: Promise<void> = Promise.resolve();
  private readonly handoff = new Set<Promise<void>>();
  private owner: string | null = null;
  private epoch = 0;
  private closed = false;
  private durableState: PersistentBrowserControlState | undefined;
  private barriers = 0;
  private fenced = false;

  constructor(
    agentId: string | null,
    onGenerationChange: () => void = () => {},
    persistent?: PersistentBrowserControl,
  ) {
    this.agentId = agentId;
    this.onGenerationChange = onGenerationChange;
    this.persistent = persistent;
    this.durableState = persistent?.initial;
  }

  get controller() {
    return this.controlPending ? null : this.owner;
  }

  get controllingSession() {
    return this.durableState?.humanSessionId ?? null;
  }

  get controlPending() {
    return this.barriers > 0 || this.fenced;
  }

  get generation() {
    return this.durableState?.generation ?? this.epoch;
  }

  private enqueue<A>(run: () => Promise<A>): Promise<A> {
    this.latestHuman = null;
    const result = this.tail.then(run);
    this.tail = result.then(
      () => this.pending,
      () => this.pending,
    );
    return result;
  }

  /** An action can respond before its navigation commits, while later actions still wait. */
  track(work: Promise<unknown>) {
    this.pending = Promise.all([this.pending, settle(work)]).then(() => undefined);
  }

  /** Viewer input stays responsive, but control handoffs still drain its navigations. */
  trackUntilHandoff(work: Promise<unknown>) {
    const settled = settle(work).finally(() => {
      this.handoff.delete(settled);
    });
    this.handoff.add(settled);
  }

  private assertOpen() {
    if (this.closed)
      throw new BrowserControlInterrupted({
        message: "This browser tab is closed.",
        reason: "closed",
      });
  }

  private changeOwner(owner: string | null) {
    this.latestHuman = null;
    this.owner = owner;
    this.epoch++;
    this.onGenerationChange();
  }

  private generationMatches(expected: number | undefined) {
    return this.durableState === undefined || this.durableState.generation === expected;
  }

  private ownedBarrier(owner: string | null, complete: () => Promise<void>) {
    this.barriers++;
    this.changeOwner(owner);
    return this.enqueue(async () => {
      try {
        await Promise.all(this.handoff);
        await complete();
      } catch (cause) {
        this.fenced = true;
        throw cause;
      } finally {
        this.barriers--;
      }
    });
  }

  private async persistOwner(humanSessionId: string | null) {
    this.assertOpen();
    const previous = this.durableState!;
    const next = { generation: previous.generation + 1, humanSessionId };
    if (!(await this.persistent!.persist(previous, next))) {
      throw new BrowserControlInterrupted({ message: "Browser control could not be confirmed." });
    }
    this.durableState = next;
  }

  private async action<A>(allowed: () => boolean, run: () => Promise<A>, deadlineMs?: number) {
    this.assertOpen();
    if (!allowed())
      throw new BrowserControlInterrupted({ message: "You do not control this browser tab." });
    const epoch = this.epoch;
    return this.enqueue(async () => {
      this.assertOpen();
      if (epoch !== this.epoch || !allowed()) throw new BrowserControlInterrupted();
      if (deadlineMs !== undefined && performance.now() >= deadlineMs) {
        throw new DOMException(
          "This browser request expired before it could start.",
          "TimeoutError",
        );
      }
      return run();
    });
  }

  agentMayAct(agentId: string) {
    return this.agentId === null || this.agentId === agentId;
  }

  agent<A>(agentId: string, run: () => Promise<A>, deadlineMs?: number, generation?: number) {
    if (!this.agentMayAct(agentId))
      return Promise.reject(
        new BrowserControlInterrupted({
          message: "This tab belongs to another agent.",
          reason: "agentMismatch",
        }),
      );
    if (this.owner !== null || this.controllingSession !== null)
      return Promise.reject(
        new BrowserControlInterrupted({
          message: "A human controls this tab.",
          reason: "humanControl",
        }),
      );
    return this.action(
      () => this.agentCanActNow(agentId) && this.generationMatches(generation),
      run,
      deadlineMs,
    );
  }

  agentCanActNow(agentId: string) {
    return (
      this.agentMayAct(agentId) &&
      this.owner === null &&
      this.controllingSession === null &&
      !this.controlPending
    );
  }

  /** Read without control or queueing so agents can observe without delaying human input. */
  observe<A>(run: () => Promise<A>) {
    this.assertOpen();
    return run();
  }

  system<A>(run: () => Promise<A>) {
    this.assertOpen();
    return this.enqueue(async () => {
      this.assertOpen();
      return run();
    });
  }

  human<A>(viewerId: string, run: () => Promise<A>, generation?: number) {
    return this.action(
      () => this.controller === viewerId && this.generationMatches(generation),
      run,
    );
  }

  /**
   * Merge into only adjacent waiting work with the same key; the running action and
   * intervening actions keep their order. Work sharing a key must share its input type.
   */
  humanLatest<A>(
    viewerId: string,
    key: string,
    input: A,
    run: (input: A) => Promise<void>,
    merge: (waiting: A, next: A) => A = (_waiting, next) => next,
    generation?: number,
  ): Promise<void> {
    if (this.closed || this.controller !== viewerId || !this.generationMatches(generation)) {
      return this.human(viewerId, () => run(input), generation);
    }
    const latest = this.latestHuman;
    if (latest?.entry.viewerId === viewerId && latest.entry.key === key) {
      latest.entry.input = merge(latest.entry.input as A, input);
      latest.entry.run = run;
      return latest.result;
    }
    const entry = { viewerId, key, input, run };
    const result = this.human(
      viewerId,
      async () => {
        if (this.latestHuman?.entry === entry) this.latestHuman = null;
        await entry.run(entry.input);
      },
      generation,
    );
    this.latestHuman = { entry, result };
    return result;
  }

  async take(viewerId: string, humanSessionId?: string, generation?: number) {
    this.assertOpen();
    if (this.owner !== null && this.owner !== viewerId) {
      throw new BrowserControlInterrupted({ message: "Another viewer controls this browser tab." });
    }
    if (this.durableState !== undefined) {
      if (
        !humanSessionId ||
        !this.generationMatches(generation) ||
        this.controlPending ||
        (this.controllingSession !== null && this.controllingSession !== humanSessionId)
      ) {
        throw new BrowserControlInterrupted();
      }
      if (this.owner !== viewerId) {
        await this.ownedBarrier(viewerId, async () => {
          if (this.controllingSession === null) await this.persistOwner(humanSessionId);
        });
      }
      this.assertOpen();
      if (this.controller !== viewerId) throw new BrowserControlInterrupted();
      return;
    }
    if (this.owner !== viewerId) this.changeOwner(viewerId);
    return this.human(viewerId, async () => {});
  }

  async release(
    viewerId: string,
    afterDrain: () => Promise<void> = async () => {},
    generation?: number,
  ) {
    this.assertOpen();
    if (this.owner !== viewerId) {
      throw new BrowserControlInterrupted({
        message: "Only the controlling viewer can release this browser tab.",
      });
    }
    if (this.durableState !== undefined) {
      if (this.controlPending || !this.generationMatches(generation)) {
        throw new BrowserControlInterrupted();
      }
      return this.ownedBarrier(null, async () => {
        await afterDrain();
        await this.persistOwner(null);
      });
    }
    this.changeOwner(null);
    await this.enqueue(async () => {
      await Promise.all(this.handoff);
      await afterDrain();
    });
  }

  async disconnect(viewerId: string, afterDrain?: () => Promise<void>) {
    if (this.closed || this.owner !== viewerId) return;
    if (this.durableState !== undefined) {
      await this.ownedBarrier(null, async () => {
        await afterDrain?.();
      });
    } else {
      await this.release(viewerId, afterDrain);
    }
  }

  async close() {
    if (!this.closed) {
      this.closed = true;
      this.changeOwner(null);
    }
    await this.tail;
  }
}
