<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import AgentSidebar from "./components/AgentSidebar.vue";
import AgentDetail from "./components/AgentDetail.vue";
import type { AgentInfo } from "./types";

const agents = ref<AgentInfo[]>([]);
const selectedId = ref<string | null>(null);
const initialLoading = ref(true);
const refreshing = ref(false);
const error = ref<string | null>(null);

const selectedAgent = computed(
  () => agents.value.find((agent) => agent.id === selectedId.value) ?? null,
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
}

function selectAgent(id: string) {
  selectedId.value = id;
}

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
        @refresh="loadAgents"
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
