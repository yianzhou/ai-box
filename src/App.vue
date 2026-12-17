<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import AgentSidebar from "./components/AgentSidebar.vue";
import AgentDetail from "./components/AgentDetail.vue";
import type { AgentInfo, ConfigCategory, SessionGroup } from "./types";

const PROJECT_PATH_KEY = "ai-box.projectPath";

function readStoredProjectPath(): string | null {
  try {
    return localStorage.getItem(PROJECT_PATH_KEY) || null;
  } catch {
    return null;
  }
}

const agents = ref<AgentInfo[]>([]);
const selectedId = ref<string | null>(null);
const initialLoading = ref(true);
const refreshing = ref(false);
const error = ref<string | null>(null);

const projectPath = ref<string | null>(readStoredProjectPath());
const projectConfigs = ref<Record<string, ConfigCategory[]>>({});
const projectLoading = ref(false);
const projectError = ref<string | null>(null);
let projectRequestId = 0;

const selectedAgent = computed(
  () => agents.value.find((agent) => agent.id === selectedId.value) ?? null,
);

const selectedProjectConfig = computed(() =>
  selectedId.value ? projectConfigs.value[selectedId.value] ?? null : null,
);

const sessionGroups = ref<Record<string, SessionGroup[]>>({});
const sessionsLoading = ref(false);
const sessionsError = ref<string | null>(null);
let sessionsRequestId = 0;
let sessionsInFlightAgent: string | null = null;

const selectedSessionGroups = computed(() =>
  selectedId.value ? sessionGroups.value[selectedId.value] ?? null : null,
);

async function loadAgents() {
  if (refreshing.value) return;
  refreshing.value = true;
  error.value = null;
  try {
    const result = await invoke<AgentInfo[]>("detect_agents");
    agents.value = result;
    if (!selectedId.value || !result.some((agent) => agent.id === selectedId.value)) {
      selectedId.value = result[0]?.id ?? null;
    }
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    initialLoading.value = false;
    refreshing.value = false;
  }
  if (selectedId.value) {
    await loadProjectConfig(selectedId.value, true);
    sessionGroups.value = {};
    await loadSessions(selectedId.value, true);
  }
}

async function loadSessions(agentId: string, force = false) {
  const agent = agents.value.find((item) => item.id === agentId);
  if (!agent?.installed) {
    sessionsRequestId += 1;
    sessionsInFlightAgent = null;
    sessionsLoading.value = false;
    sessionsError.value = null;
    return;
  }
  if (!force && sessionGroups.value[agentId]) {
    sessionsRequestId += 1;
    sessionsInFlightAgent = null;
    sessionsLoading.value = false;
    sessionsError.value = null;
    return;
  }
  if (!force && sessionsLoading.value && sessionsInFlightAgent === agentId) {
    return;
  }
  const requestId = ++sessionsRequestId;
  sessionsInFlightAgent = agentId;
  sessionsLoading.value = true;
  sessionsError.value = null;
  try {
    const result = await invoke<SessionGroup[]>("list_agent_sessions", {
      agentId,
    });
    if (requestId !== sessionsRequestId) return;
    sessionGroups.value = { ...sessionGroups.value, [agentId]: result };
  } catch (err) {
    if (requestId !== sessionsRequestId) return;
    sessionsError.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (requestId === sessionsRequestId) {
      sessionsLoading.value = false;
      sessionsInFlightAgent = null;
    }
  }
}

function reloadSessions() {
  if (selectedId.value) {
    void loadSessions(selectedId.value, true);
  }
}

async function loadProjectConfig(agentId: string, force = false) {
  const path = projectPath.value;
  if (!path) {
    projectLoading.value = false;
    projectError.value = null;
    return;
  }
  if (!force && projectConfigs.value[agentId]) {
    projectError.value = null;
    return;
  }
  const requestId = ++projectRequestId;
  projectLoading.value = true;
  projectError.value = null;
  try {
    const result = await invoke<ConfigCategory[]>("inspect_project_config", {
      agentId,
      projectPath: path,
    });
    if (requestId !== projectRequestId) return;
    projectConfigs.value = { ...projectConfigs.value, [agentId]: result };
  } catch (err) {
    if (requestId !== projectRequestId) return;
    projectError.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (requestId === projectRequestId) {
      projectLoading.value = false;
    }
  }
}

async function chooseProject() {
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择项目文件夹",
    });
    if (typeof selected !== "string") return;
    projectPath.value = selected;
    try {
      localStorage.setItem(PROJECT_PATH_KEY, selected);
    } catch {
      // localStorage unavailable: selection still works for this session
    }
    projectConfigs.value = {};
  } catch (err) {
    projectError.value = err instanceof Error ? err.message : String(err);
  }
}

function clearProject() {
  projectPath.value = null;
  try {
    localStorage.removeItem(PROJECT_PATH_KEY);
  } catch {
    // ignore
  }
  projectConfigs.value = {};
  projectError.value = null;
  projectLoading.value = false;
  projectRequestId += 1;
}

function reloadProject() {
  if (selectedId.value) {
    void loadProjectConfig(selectedId.value, true);
  }
}

function selectAgent(id: string) {
  selectedId.value = id;
}

watch([selectedId, projectPath], ([agentId]) => {
  if (!agentId || !projectPath.value) return;
  void loadProjectConfig(agentId);
});

watch(selectedId, (agentId) => {
  if (!agentId) {
    sessionsRequestId += 1;
    sessionsInFlightAgent = null;
    sessionsLoading.value = false;
    sessionsError.value = null;
    return;
  }
  void loadSessions(agentId);
});

onMounted(() => {
  void loadAgents();
});
</script>

<template>
  <div class="app">
    <AgentSidebar
      :agents="agents"
      :selected-id="selectedId"
      :loading="initialLoading"
      @select="selectAgent"
    />
    <main class="content">
      <AgentDetail
        :agent="selectedAgent"
        :initial-loading="initialLoading"
        :refreshing="refreshing"
        :error="error"
        :project-path="projectPath"
        :project-config="selectedProjectConfig"
        :project-loading="projectLoading"
        :project-error="projectError"
        :session-groups="selectedSessionGroups"
        :session-loading="sessionsLoading"
        :session-error="sessionsError"
        @refresh="loadAgents"
        @choose-project="chooseProject"
        @clear-project="clearProject"
        @reload-project="reloadProject"
        @reload-sessions="reloadSessions"
      />
    </main>
  </div>
</template>

<style scoped>
.app {
  display: flex;
  height: 100%;
  overflow: hidden;
}

.content {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
}
</style>
