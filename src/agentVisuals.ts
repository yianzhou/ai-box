export interface AgentVisual {
  monogram: string;
  /** CSS background used by the placeholder badge. */
  badge: string;
}

const FALLBACK_BADGE = "linear-gradient(135deg, #8b93a1, #6b7280)";

const AGENT_VISUALS: Record<string, AgentVisual> = {
  antigravity: {
    monogram: "Ag",
    badge: "linear-gradient(135deg, #8b5cf6, #3b82f6)",
  },
  "antigravity-cli": {
    monogram: "Ag",
    badge: "linear-gradient(135deg, #64748b, #334155)",
  },
  "claude-code": {
    monogram: "CC",
    badge: "linear-gradient(135deg, #e08b6d, #d97757)",
  },
  codebuddy: {
    monogram: "CB",
    badge: "linear-gradient(135deg, #4ade80, #16a34a)",
  },
  codex: {
    monogram: "GPT",
    badge: "linear-gradient(135deg, #16b8a6, #0e8f80)",
  },
  "deepseek-harness": {
    monogram: "DS",
    badge: "linear-gradient(135deg, #6b8cff, #4d6bfe)",
  },
  "github-copilot": {
    monogram: "GC",
    badge: "linear-gradient(135deg, #a371f7, #6e40c9)",
  },
  workbuddy: {
    monogram: "WB",
    badge: "linear-gradient(135deg, #5b8cff, #7c5cff)",
  },
};

export function visualFor(agentId: string, agentName = ""): AgentVisual {
  return (
    AGENT_VISUALS[agentId] ?? {
      monogram: agentName.slice(0, 1).toUpperCase() || "?",
      badge: FALLBACK_BADGE,
    }
  );
}
