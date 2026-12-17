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
  codex: {
    monogram: "Cx",
    badge: "linear-gradient(135deg, #16b8a6, #0e8f80)",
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
