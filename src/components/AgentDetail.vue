<script setup lang="ts">
import { computed } from "vue";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { AgentInfo, AgentInstallation, ConfigCategory } from "../types";
import { visualFor } from "../agentVisuals";

const props = defineProps<{
  agent: AgentInfo | null;
  initialLoading: boolean;
  refreshing: boolean;
  error: string | null;
  projectPath: string | null;
  projectConfig: ConfigCategory[] | null;
  projectLoading: boolean;
  projectError: string | null;
}>();

const emit = defineEmits<{
  (e: "refresh"): void;
  (e: "choose-project"): void;
  (e: "clear-project"): void;
  (e: "reload-project"): void;
}>();

const visual = computed(() =>
  props.agent ? visualFor(props.agent.id, props.agent.name) : null,
);

const busy = computed(() => props.initialLoading || props.refreshing);

function sourceLabel(source: AgentInstallation["source"]): string {
  return source === "path" ? "通过 PATH 检测到" : "在常见安装位置检测到";
}

const configLocationCount = computed(
  () =>
    props.agent?.config.reduce(
      (total, category) => total + category.entries.length,
      0,
    ) ?? 0,
);

const projectLocationCount = computed(
  () =>
    props.projectConfig?.reduce(
      (total, category) => total + category.entries.length,
      0,
    ) ?? 0,
);

async function revealLocation(path: string) {
  try {
    await revealItemInDir(path);
  } catch (err) {
    console.error("无法在资源管理器中显示该位置：", err);
  }
}
</script>

<template>
  <div class="detail">
    <header class="detail-top">
      <span class="detail-caption">Agent 详情</span>
      <button
        type="button"
        class="refresh-btn"
        :disabled="busy"
        @click="emit('refresh')"
      >
        <svg
          class="refresh-icon"
          :class="{ spinning: busy }"
          viewBox="0 0 16 16"
          aria-hidden="true"
        >
          <path
            d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
          />
          <path
            d="M13.6 2.4v2.9h-2.9"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
        <span>{{ refreshing ? "检测中…" : "重新检测" }}</span>
      </button>
    </header>

    <div v-if="error" class="banner" role="alert">
      <span class="banner-text">检测失败：{{ error }}</span>
      <button
        type="button"
        class="banner-action"
        :disabled="busy"
        @click="emit('refresh')"
      >
        重试
      </button>
    </div>

    <div v-if="initialLoading" class="state">
      <span class="spinner" aria-hidden="true"></span>
      <p>正在检测本机 Agent 安装情况…</p>
    </div>

    <template v-else-if="agent && visual">
      <section class="hero">
        <span class="hero-badge" :style="{ background: visual.badge }">
          {{ visual.monogram }}
        </span>
        <div class="hero-info">
          <h1 class="hero-name">{{ agent.name }}</h1>
          <span class="pill" :class="agent.installed ? 'is-installed' : 'is-missing'">
            <span class="pill-dot" aria-hidden="true"></span>
            {{ agent.installed ? "已安装" : "未安装" }}
          </span>
        </div>
      </section>

      <section class="block">
        <div class="block-head">
          <h2 class="block-title">安装目录</h2>
          <span v-if="agent.installed" class="block-count">
            共 {{ agent.installations.length }} 处安装
          </span>
        </div>

        <ul v-if="agent.installed" class="install-list">
          <li
            v-for="(installation, index) in agent.installations"
            :key="installation.installDir"
            class="install-card"
          >
            <span class="install-index" aria-hidden="true">{{ index + 1 }}</span>
            <div class="install-body">
              <code class="install-path">{{ installation.installDir }}</code>
              <p v-if="installation.executablePath" class="install-meta">
                可执行文件：<code class="meta-code">{{ installation.executablePath }}</code>
              </p>
              <p class="install-meta">{{ sourceLabel(installation.source) }}</p>
            </div>
          </li>
        </ul>

        <div v-else class="empty">
          <svg class="empty-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path
              d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linejoin="round"
            />
            <path
              d="M9 13.25h6"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
            />
          </svg>
          <p class="empty-title">未在本机检测到 {{ agent.name }}</p>
          <p class="empty-desc">已检查系统 PATH 与常见安装位置</p>
        </div>
      </section>

      <section v-if="agent.config.length" class="block">
        <div class="block-head">
          <h2 class="block-title">全局配置</h2>
          <span class="block-count">共 {{ configLocationCount }} 处 · 本机所有项目生效</span>
        </div>

        <div class="config-groups">
          <div
            v-for="category in agent.config"
            :key="category.kind"
            class="config-group"
          >
            <h3 class="config-label">{{ category.label }}</h3>
            <ul class="config-list">
              <li
                v-for="entry in category.entries"
                :key="entry.path"
                class="config-card"
              >
                <button
                  type="button"
                  class="config-path-btn"
                  :title="`在资源管理器中显示：${entry.path}`"
                  @click="revealLocation(entry.path)"
                >
                  <code class="config-path">{{ entry.path }}</code>
                  <svg class="config-open-icon" viewBox="0 0 16 16" aria-hidden="true">
                    <path
                      d="M2 5a1.5 1.5 0 0 1 1.5-1.5h2.7l1.3 1.5h4.5A1.5 1.5 0 0 1 13.5 6.5v5A1.5 1.5 0 0 1 12 13H3.5A1.5 1.5 0 0 1 2 11.5z"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>

                <div v-if="entry.items.length" class="config-items">
                  <span
                    v-for="item in entry.items"
                    :key="item"
                    class="config-item"
                  >
                    {{ item }}
                  </span>
                </div>
                <p v-else-if="entry.kind === 'dir'" class="config-empty">空目录</p>
              </li>
            </ul>
          </div>
        </div>
      </section>

      <section class="block">
        <div class="block-head">
          <h2 class="block-title">项目级配置</h2>
          <span v-if="projectPath && projectConfig" class="block-count">
            共 {{ projectLocationCount }} 处 · 仅当前项目生效
          </span>
        </div>

        <div v-if="!projectPath" class="empty project-empty">
          <svg class="empty-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path
              d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linejoin="round"
            />
            <path
              d="M12 11.5v4.5M9.75 13.75h4.5"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
            />
          </svg>
          <p class="empty-title">未选择项目文件夹</p>
          <p class="empty-desc">
            选择项目文件夹后，查看 {{ agent.name }} 在该项目内的配置
          </p>
          <button type="button" class="pick-btn" @click="emit('choose-project')">
            选择文件夹
          </button>
        </div>

        <template v-else>
          <div class="project-bar">
            <button
              type="button"
              class="config-path-btn project-path-btn"
              :title="`在资源管理器中显示：${projectPath}`"
              @click="revealLocation(projectPath)"
            >
              <code class="config-path">{{ projectPath }}</code>
              <svg class="config-open-icon" viewBox="0 0 16 16" aria-hidden="true">
                <path
                  d="M2 5a1.5 1.5 0 0 1 1.5-1.5h2.7l1.3 1.5h4.5A1.5 1.5 0 0 1 13.5 6.5v5A1.5 1.5 0 0 1 12 13H3.5A1.5 1.5 0 0 1 2 11.5z"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.3"
                  stroke-linejoin="round"
                />
              </svg>
            </button>
            <button type="button" class="mini-btn" @click="emit('choose-project')">
              更换
            </button>
            <button type="button" class="mini-btn" @click="emit('clear-project')">
              清除
            </button>
          </div>

          <div v-if="projectLoading" class="project-state">
            <span class="spinner project-spinner" aria-hidden="true"></span>
            <span>正在读取项目配置…</span>
          </div>

          <div v-else-if="projectError" class="banner project-banner" role="alert">
            <span class="banner-text">读取失败：{{ projectError }}</span>
            <button
              type="button"
              class="banner-action"
              @click="emit('reload-project')"
            >
              重试
            </button>
          </div>

          <div v-else-if="projectConfig && projectConfig.length" class="config-groups">
            <div
              v-for="category in projectConfig"
              :key="category.kind"
              class="config-group"
            >
              <h3 class="config-label">{{ category.label }}</h3>
              <ul class="config-list">
                <li
                  v-for="entry in category.entries"
                  :key="entry.path"
                  class="config-card"
                >
                  <button
                    type="button"
                    class="config-path-btn"
                    :title="`在资源管理器中显示：${entry.path}`"
                    @click="revealLocation(entry.path)"
                  >
                    <code class="config-path">{{ entry.path }}</code>
                    <svg class="config-open-icon" viewBox="0 0 16 16" aria-hidden="true">
                      <path
                        d="M2 5a1.5 1.5 0 0 1 1.5-1.5h2.7l1.3 1.5h4.5A1.5 1.5 0 0 1 13.5 6.5v5A1.5 1.5 0 0 1 12 13H3.5A1.5 1.5 0 0 1 2 11.5z"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.3"
                        stroke-linejoin="round"
                      />
                    </svg>
                  </button>

                  <div v-if="entry.items.length" class="config-items">
                    <span
                      v-for="item in entry.items"
                      :key="item"
                      class="config-item"
                    >
                      {{ item }}
                    </span>
                  </div>
                  <p v-else-if="entry.kind === 'dir'" class="config-empty">空目录</p>
                </li>
              </ul>
            </div>
          </div>

          <div v-else class="empty project-empty">
            <p class="empty-title">未检测到 {{ agent.name }} 的项目级配置</p>
            <p class="empty-desc">
              已检查该项目下常见的规则、技能、MCP、插件与设置位置
            </p>
          </div>
        </template>
      </section>
    </template>

    <div v-else class="state">
      <p>请选择左侧的 Agent 查看本机详情</p>
    </div>
  </div>
</template>

<style scoped>
.detail {
  max-width: 820px;
  padding: 20px 28px 32px;
}

.detail-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 32px;
}

.detail-caption {
  font-size: 13px;
  font-weight: 500;
  color: var(--text-3);
  letter-spacing: 0.02em;
}

.refresh-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--panel);
  color: var(--text-2);
  font-size: 13px;
  font-weight: 500;
  transition: border-color 0.15s ease, color 0.15s ease, background-color 0.15s ease;
}

.refresh-btn:hover:not(:disabled) {
  color: var(--text);
  border-color: var(--text-3);
}

.refresh-btn:active:not(:disabled) {
  background: var(--hover);
}

.refresh-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.refresh-btn:disabled {
  opacity: 0.6;
}

.refresh-icon {
  width: 14px;
  height: 14px;
}

.refresh-icon.spinning {
  animation: spin 0.9s linear infinite;
}

.banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 16px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--danger-soft);
  color: var(--danger);
  font-size: 12.5px;
}

.banner-text {
  min-width: 0;
  word-break: break-word;
}

.banner-action {
  flex: none;
  font-weight: 600;
  color: inherit;
  text-decoration: underline;
  text-underline-offset: 2px;
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  padding: 96px 24px;
  color: var(--text-3);
  font-size: 13px;
  text-align: center;
}

.state p {
  margin: 0;
}

.spinner {
  width: 22px;
  height: 22px;
  border-radius: 50%;
  border: 2px solid var(--border);
  border-top-color: var(--accent);
  animation: spin 0.8s linear infinite;
}

.hero {
  display: flex;
  align-items: center;
  gap: 14px;
  margin-top: 22px;
}

.hero-badge {
  width: 44px;
  height: 44px;
  flex: none;
  display: grid;
  place-items: center;
  border-radius: 12px;
  color: #ffffff;
  font-size: 16px;
  font-weight: 700;
  letter-spacing: 0.01em;
  box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.12);
}

.hero-info {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.hero-name {
  margin: 0;
  font-size: 20px;
  font-weight: 650;
  line-height: 1.25;
  letter-spacing: -0.01em;
}

.pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  align-self: flex-start;
  padding: 1px 8px 1px 7px;
  border-radius: 999px;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.6;
}

.pill-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}

.pill.is-installed {
  color: var(--ok);
  background: var(--ok-soft);
}

.pill.is-missing {
  color: var(--text-2);
  background: var(--muted-soft);
}

.block {
  margin-top: 28px;
}

.block-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 10px;
}

.block-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--text-2);
}

.block-count {
  font-size: 12px;
  color: var(--text-3);
}

.install-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.install-card {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 14px 16px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 1px 2px rgba(16, 24, 40, 0.03);
}

.install-index {
  flex: none;
  width: 22px;
  height: 22px;
  margin-top: 1px;
  display: grid;
  place-items: center;
  border-radius: 6px;
  background: var(--muted-soft);
  color: var(--text-2);
  font-size: 11.5px;
  font-weight: 600;
}

.install-body {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.install-path {
  display: block;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--code-bg);
  color: var(--text);
  font-size: 12.5px;
  line-height: 1.5;
  word-break: break-all;
}

.install-meta {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-3);
  word-break: break-all;
}

.meta-code {
  font-size: 11.5px;
  color: var(--text-2);
}

.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 40px 24px;
  text-align: center;
  background: var(--panel);
  border: 1px dashed var(--border);
  border-radius: 12px;
}

.empty-icon {
  width: 32px;
  height: 32px;
  margin-bottom: 10px;
  color: var(--text-3);
}

.empty-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--text);
}

.empty-desc {
  margin: 4px 0 0;
  font-size: 12.5px;
  color: var(--text-3);
}

.config-groups {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.config-label {
  margin: 0 0 7px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-3);
  letter-spacing: 0.02em;
}

.config-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.config-card {
  padding: 10px 12px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: 0 1px 2px rgba(16, 24, 40, 0.03);
}

.config-path-btn {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 7px 10px;
  border-radius: 7px;
  background: var(--code-bg);
  text-align: left;
  transition: background-color 0.15s ease;
}

.config-path-btn:hover {
  background: var(--selected);
}

.config-path-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.config-path {
  flex: 1;
  min-width: 0;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--text);
  word-break: break-all;
  transition: color 0.15s ease;
}

.config-open-icon {
  flex: none;
  width: 14px;
  height: 14px;
  color: var(--text-3);
  transition: color 0.15s ease;
}

.config-path-btn:hover .config-path,
.config-path-btn:hover .config-open-icon {
  color: var(--accent);
}

.config-items {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
}

.config-item {
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--muted-soft);
  color: var(--text-2);
  font-size: 11.5px;
  line-height: 1.6;
  word-break: break-all;
}

.config-empty {
  margin: 8px 0 0;
  font-size: 12px;
  color: var(--text-3);
}

.project-empty {
  padding: 32px 24px;
}

.pick-btn {
  margin-top: 14px;
  height: 32px;
  padding: 0 14px;
  border-radius: 8px;
  background: var(--accent);
  color: #ffffff;
  font-size: 13px;
  font-weight: 500;
  transition: opacity 0.15s ease;
}

.pick-btn:hover {
  opacity: 0.88;
}

.pick-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}

.project-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
}

.project-path-btn {
  flex: 1;
  min-width: 0;
  border-radius: 10px;
}

.mini-btn {
  flex: none;
  height: 32px;
  padding: 0 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--panel);
  color: var(--text-2);
  font-size: 12.5px;
  font-weight: 500;
  transition: border-color 0.15s ease, color 0.15s ease, background-color 0.15s ease;
}

.mini-btn:hover {
  color: var(--text);
  border-color: var(--text-3);
}

.mini-btn:active {
  background: var(--hover);
}

.mini-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.project-state {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 18px 16px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  color: var(--text-3);
  font-size: 13px;
}

.project-spinner {
  width: 16px;
  height: 16px;
  border-width: 1.5px;
}

.project-banner {
  margin-top: 0;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
