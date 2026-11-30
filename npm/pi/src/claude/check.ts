// The tools Claude Code reports for a turn, checked against pi's (D5 of the assistant's spec):
// Claude Code says which tools a run has in its `system`/`init` message, and a turn whose Claude
// Code has a tool pi did not give it, or that answers before saying, is stopped before anything
// of it reaches pi. gruntas's assistant runs pi with this provider (the provider-only entry) and
// reads a turn stopped this way as its harness refused.

import type { Tool } from "@earendil-works/pi-ai";
import { MCP_PREFIX } from "./transcript.ts";

/** What a turn stopped for tools beyond pi's says (gruntas's `assistant/pi.rs`, `BEYOND_PI`). */
export const BEYOND_PI = "Claude Code reported tools beyond pi's";

/**
 * The tools a `system`/`init` reports beyond pi's own over its MCP server (`mcp__pi__<tool>`):
 * none when it has pi's tools or fewer. A list that is no list counts as more.
 */
export function beyondPi(reported: unknown, tools: readonly Pick<Tool, "name">[]): string[] {
	if (!Array.isArray(reported)) return ["(no tool list)"];
	const own = new Set(tools.map((t) => MCP_PREFIX + t.name));
	return reported.map((t) => (typeof t === "string" ? t : "(not a name)")).filter((t) => !own.has(t));
}

/** One Claude Code process's check: each message it sends, seen in order. */
export class ToolCheck {
	private checked = false;
	private readonly tools: readonly Pick<Tool, "name">[];
	constructor(tools: readonly Pick<Tool, "name">[]) {
		this.tools = tools;
	}

	/** Why the turn stops at `m`, if it does: every `init` is checked, and nothing of a turn comes before the first. */
	see(m: { type?: unknown; subtype?: unknown; tools?: unknown }): string | undefined {
		if (m.type === "system" && m.subtype === "init") {
			const extra = beyondPi(m.tools, this.tools);
			if (extra.length > 0) return `gruntas: ${BEYOND_PI} (${extra.join(", ")}), so the turn was stopped`;
			this.checked = true;
		} else if (!this.checked && typeof m.type === "string" && ["assistant", "user", "stream_event", "result"].includes(m.type)) {
			return "gruntas: Claude Code answered before reporting its tools, so the turn was stopped";
		}
		return undefined;
	}
}
