export interface AgentInstallation {
  installDir: string;
  source: "path" | "known" | "appx";
  executablePath: string | null;
}

export type ConfigCategoryKind =
  | "global-rules"
  | "rules"
  | "memory"
  | "skills"
  | "agents"
  | "mcp"
  | "plugins"
  | "settings";

export interface ConfigEntry {
  path: string;
  kind: "file" | "dir";
  items: string[];
}

export interface ConfigCategory {
  kind: ConfigCategoryKind;
  label: string;
  entries: ConfigEntry[];
}

export interface AgentInfo {
  id: string;
  name: string;
  installed: boolean;
  installations: AgentInstallation[];
  config: ConfigCategory[];
}

export interface SessionSummary {
  sessionId: string;
  summary: string;
  projectPath: string;
  updatedAt: number;
  turnCount: number;
}

export interface SessionGroup {
  projectPath: string;
  sessions: SessionSummary[];
}

export type SessionEventKind = "text" | "reasoning" | "tool";

export interface SessionEvent {
  kind: SessionEventKind;
  text: string;
  timestamp: number;
  name?: string;
  arguments?: string;
  result?: string;
  status?: string;
}

export interface SessionTurn {
  index: number;
  userText: string;
  userTime: number;
  events: SessionEvent[];
}

export interface SessionDetailPage {
  turns: SessionTurn[];
  totalTurns: number;
  hasMore: boolean;
  nextOffset: number;
}
