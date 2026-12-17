export interface AgentInstallation {
  installDir: string;
  source: "path" | "known";
  executablePath: string | null;
}

export interface AgentInfo {
  id: string;
  name: string;
  installed: boolean;
  installations: AgentInstallation[];
}
