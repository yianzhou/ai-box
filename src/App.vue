<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import AgentSidebar from "./components/AgentSidebar.vue";
import AgentDetail from "./components/AgentDetail.vue";
import type { AgentInfo, ConfigCategory } from "./types";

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
        @refresh="loadAgents"
        @choose-project="chooseProject"
        @clear-project="clearProject"
        @reload-project="reloadProject"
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
