<script setup lang="ts">
import type { AgentInfo } from "../types";
import { visualFor } from "../agentVisuals";

defineProps<{
  agents: AgentInfo[];
  selectedId: string | null;
  loading: boolean;
}>();

defineEmits<{ (e: "select", id: string): void }>();

function visual(agent: AgentInfo) {
  return visualFor(agent.id, agent.name);
}
</script>

<template>
  <aside class="sidebar">
    <div class="brand">
      <span class="brand-mark" aria-hidden="true">AI</span>
      <div class="brand-text">
        <span class="brand-name">AI Box</span>
        <span class="brand-sub">本机 Agent</span>
      </div>
    </div>

    <nav class="nav" aria-label="Agent 列表">
      <button
        v-for="agent in agents"
        :key="agent.id"
        type="button"
        class="nav-item"
        :class="{ active: agent.id === selectedId }"
        :aria-current="agent.id === selectedId ? 'page' : undefined"
        @click="$emit('select', agent.id)"
      >
        <span class="nav-badge" :style="{ background: visual(agent).badge }">
          {{ visual(agent).monogram }}
        </span>
        <span class="nav-name">{{ agent.name }}</span>
        <span
          class="nav-status"
          :class="agent.installed ? 'is-installed' : 'is-missing'"
          :title="agent.installed ? '已安装' : '未安装'"
          :aria-label="agent.installed ? '已安装' : '未安装'"
          role="img"
        />
      </button>

      <p v-if="agents.length === 0" class="nav-placeholder">
        {{ loading ? "正在检测…" : "暂无 Agent 数据" }}
      </p>
    </nav>
  </aside>
</template>

<style scoped>
.sidebar {
  width: 216px;
  flex: none;
  display: flex;
  flex-direction: column;
  padding: 16px 12px 12px;
  background: var(--sidebar-bg);
  border-right: 1px solid var(--border);
  user-select: none;
}

.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 8px 18px;
}

.brand-mark {
  width: 28px;
  height: 28px;
  flex: none;
  display: grid;
  place-items: center;
  border-radius: 8px;
  background: linear-gradient(135deg, #4f7cff, #7c5cff);
  color: #ffffff;
  font-size: 11px;
  font-weight: 700;
  letter-spacing: -0.02em;
}

.brand-text {
  display: flex;
  flex-direction: column;
  line-height: 1.3;
  min-width: 0;
}

.brand-name {
  font-size: 14px;
  font-weight: 600;
}

.brand-sub {
  font-size: 11px;
  color: var(--text-3);
}

.nav {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 10px;
  text-align: left;
  color: var(--text-2);
  transition: background-color 0.15s ease, color 0.15s ease;
}

.nav-item:hover {
  background: var(--hover);
  color: var(--text);
}

.nav-item:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.nav-item.active {
  background: var(--selected);
  color: var(--text);
}

.nav-item.active .nav-name {
  font-weight: 600;
}

.nav-badge {
  width: 28px;
  height: 28px;
  flex: none;
  display: grid;
  place-items: center;
  border-radius: 8px;
  color: #ffffff;
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.01em;
  box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.12);
}

.nav-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 13.5px;
}

.nav-status {
  width: 8px;
  height: 8px;
  flex: none;
  border-radius: 50%;
}

.nav-status.is-installed {
  background: var(--ok);
}

.nav-status.is-missing {
  box-shadow: inset 0 0 0 1.5px var(--text-3);
}

.nav-placeholder {
  margin: 8px 10px;
  font-size: 12.5px;
  color: var(--text-3);
}
</style>
