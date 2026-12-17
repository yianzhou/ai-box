export interface AgentInstallation {
  installDir: string;
  source: "path" | "known";
  executablePath: string | null;
}

export type ConfigCategoryKind =
  | "global-rules"
  | "rules"
  | "memory"
  | "skills"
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
