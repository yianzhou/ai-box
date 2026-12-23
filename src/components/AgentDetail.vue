<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type {
  AgentInfo,
  AgentInstallation,
  ConfigCategory,
  ConfigEntry,
  SessionGroup,
  SessionSummary,
} from "../types";
import { visualFor } from "../agentVisuals";
import SessionDetailModal from "./SessionDetailModal.vue";

const SESSIONS_PAGE_SIZE = 10;

const props = defineProps<{
  agent: AgentInfo | null;
  initialLoading: boolean;
  refreshing: boolean;
  error: string | null;
  projectPath: string | null;
  projectConfig: ConfigCategory[] | null;
  projectLoading: boolean;
  projectError: string | null;
  sessionGroups: SessionGroup[] | null;
  sessionLoading: boolean;
  sessionError: string | null;
}>();

const emit = defineEmits<{
  (e: "refresh"): void;
  (e: "choose-project"): void;
  (e: "clear-project"): void;
  (e: "reload-project"): void;
  (e: "reload-sessions"): void;
}>();

const visual = computed(() =>
  props.agent ? visualFor(props.agent.id, props.agent.name) : null,
);

const busy = computed(() => props.initialLoading || props.refreshing);

function sourceLabel(source: AgentInstallation["source"]): string {
  if (source === "path") return "通过 PATH 检测到";
  if (source === "appx") return "桌面应用（MSIX 包）";
  return "在常见安装位置检测到";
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

const expandedProjects = ref<Record<string, boolean>>({});
const visibleCounts = ref<Record<string, number>>({});
const copiedSessionId = ref<string | null>(null);
const pathMenu = ref<{ x: number; y: number; path: string } | null>(null);
const activeSession = ref<{
  agentId: string;
  session: SessionSummary;
} | null>(null);
let copiedTimer: number | undefined;

const totalSessionCount = computed(
  () =>
    props.sessionGroups?.reduce(
      (total, group) => total + group.sessions.length,
      0,
    ) ?? 0,
);

watch(
  () => props.agent?.id,
  () => {
    expandedProjects.value = {};
    visibleCounts.value = {};
    copiedSessionId.value = null;
    activeSession.value = null;
    pathMenu.value = null;
  },
);

watch(
  () => props.sessionGroups,
  () => {
    visibleCounts.value = {};
  },
);

function closePathMenu() {
  pathMenu.value = null;
}

function onWindowKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") closePathMenu();
}

onMounted(() => window.addEventListener("keydown", onWindowKeydown));

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onWindowKeydown);
  if (copiedTimer) window.clearTimeout(copiedTimer);
});

function isProjectExpanded(projectPath: string): boolean {
  return Boolean(expandedProjects.value[projectPath]);
}

function toggleProject(projectPath: string) {
  expandedProjects.value = {
    ...expandedProjects.value,
    [projectPath]: !isProjectExpanded(projectPath),
  };
}

function visibleSessions(group: SessionGroup): SessionSummary[] {
  const limit = visibleCounts.value[group.projectPath] ?? SESSIONS_PAGE_SIZE;
  return group.sessions.slice(0, limit);
}

function remainingSessions(group: SessionGroup): number {
  const limit = visibleCounts.value[group.projectPath] ?? SESSIONS_PAGE_SIZE;
  return Math.max(0, group.sessions.length - limit);
}

function showMoreSessions(group: SessionGroup) {
  const current = visibleCounts.value[group.projectPath] ?? SESSIONS_PAGE_SIZE;
  visibleCounts.value = {
    ...visibleCounts.value,
    [group.projectPath]: current + SESSIONS_PAGE_SIZE,
  };
}

function formatSessionTime(ms: number): string {
  if (!ms) return "未知时间";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "未知时间";
  const pad = (value: number) => String(value).padStart(2, "0");
  const month = pad(date.getMonth() + 1);
  const day = pad(date.getDate());
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  return date.getFullYear() === new Date().getFullYear()
    ? `${month}-${day} ${time}`
    : `${date.getFullYear()}-${month}-${day} ${time}`;
}

function formatSessionTimeFull(ms: number): string {
  if (!ms) return "";
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleString("zh-CN");
}

async function copyText(text: string) {
  try {
    if (!navigator.clipboard?.writeText) {
      throw new Error("clipboard unavailable");
    }
    await navigator.clipboard.writeText(text);
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    try {
      document.execCommand("copy");
    } catch (err) {
      console.error("无法复制文本：", err);
    }
    document.body.removeChild(textarea);
  }
}

async function copySessionId(sessionId: string) {
  await copyText(sessionId);
  copiedSessionId.value = sessionId;
  if (copiedTimer) window.clearTimeout(copiedTimer);
  copiedTimer = window.setTimeout(() => {
    copiedSessionId.value = null;
  }, 1500);
}

async function revealLocation(path: string) {
  try {
    await revealItemInDir(path);
  } catch (err) {
    console.error("无法在资源管理器中显示该位置：", err);
  }
}

async function openFile(path: string) {
  try {
    await invoke("open_path", { path });
  } catch (err) {
    console.error("无法打开该文件：", err);
  }
}

function openConfigEntry(entry: ConfigEntry) {
  if (entry.kind === "dir") {
    return revealLocation(entry.path);
  }
  return openFile(entry.path);
}

function joinPath(parent: string, name: string): string {
  const separator = parent.includes("\\") ? "\\" : "/";
  return parent.endsWith(separator)
    ? `${parent}${name}`
    : `${parent}${separator}${name}`;
}

function openConfigItem(entry: ConfigEntry, item: string) {
  return openFile(joinPath(entry.path, item));
}

function configEntryTitle(entry: ConfigEntry): string {
  return entry.kind === "dir"
    ? `在资源管理器中显示：${entry.path}`
    : `打开文件：${entry.path}`;
}

function openPathMenu(event: MouseEvent) {
  const path = (event.target as HTMLElement | null)
    ?.closest<HTMLElement>("[data-path]")?.dataset.path;
  if (!path) return;
  event.preventDefault();
  pathMenu.value = {
    x: Math.min(event.clientX, window.innerWidth - 112),
    y: Math.min(event.clientY, window.innerHeight - 48),
    path,
  };
}

async function copyPath() {
  if (!pathMenu.value) return;
  await copyText(pathMenu.value.path);
  closePathMenu();
}

function openSessionDetail(session: SessionSummary) {
  if (!props.agent) return;
  activeSession.value = { agentId: props.agent.id, session };
}

function closeSessionDetail() {
  activeSession.value = null;
}
</script>

<template>
  <div class="detail" @contextmenu="openPathMenu">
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
              <button
                type="button"
                class="install-path-btn"
                :data-path="installation.installDir"
                :title="`在资源管理器中显示：${installation.installDir}`"
                @click="revealLocation(installation.installDir)"
              >
                <code class="install-path">{{ installation.installDir }}</code>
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
              <p v-if="installation.executablePath" class="install-meta">
                可执行文件：
                <button
                  type="button"
                  class="meta-link-btn"
                  :data-path="installation.executablePath"
                  :title="`在资源管理器中显示：${installation.executablePath}`"
                  @click="revealLocation(installation.executablePath)"
                >
                  <code class="meta-code">{{ installation.executablePath }}</code>
                  <svg class="config-open-icon" viewBox="0 0 16 16" aria-hidden="true">
                    <path
                      d="M9 2.5H4.5a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V6z"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                    <path
                      d="M9 2.5V6h3.5"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>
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
                  :data-path="entry.path"
                  :title="configEntryTitle(entry)"
                  @click="openConfigEntry(entry)"
                >
                  <code class="config-path">{{ entry.path }}</code>
                  <svg
                    v-if="entry.kind === 'dir'"
                    class="config-open-icon"
                    viewBox="0 0 16 16"
                    aria-hidden="true"
                  >
                    <path
                      d="M2 5a1.5 1.5 0 0 1 1.5-1.5h2.7l1.3 1.5h4.5A1.5 1.5 0 0 1 13.5 6.5v5A1.5 1.5 0 0 1 12 13H3.5A1.5 1.5 0 0 1 2 11.5z"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                  </svg>
                  <svg
                    v-else
                    class="config-open-icon"
                    viewBox="0 0 16 16"
                    aria-hidden="true"
                  >
                    <path
                      d="M9 2.5H4.5a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V6z"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                    <path
                      d="M9 2.5V6h3.5"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.3"
                      stroke-linejoin="round"
                    />
                  </svg>
                </button>

                <div v-if="entry.items.length" class="config-items">
                  <template v-for="item in entry.items" :key="item">
                    <button
                      v-if="entry.kind === 'dir'"
                      type="button"
                      class="config-item config-item-btn"
                      :data-path="joinPath(entry.path, item)"
                      :title="`打开：${joinPath(entry.path, item)}`"
                      @click="openConfigItem(entry, item)"
                    >
                      {{ item }}
                    </button>
                    <span v-else class="config-item">
                      {{ item }}
                    </span>
                  </template>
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
              :data-path="projectPath"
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
                    :data-path="entry.path"
                    :title="configEntryTitle(entry)"
                    @click="openConfigEntry(entry)"
                  >
                    <code class="config-path">{{ entry.path }}</code>
                    <svg
                      v-if="entry.kind === 'dir'"
                      class="config-open-icon"
                      viewBox="0 0 16 16"
                      aria-hidden="true"
                    >
                      <path
                        d="M2 5a1.5 1.5 0 0 1 1.5-1.5h2.7l1.3 1.5h4.5A1.5 1.5 0 0 1 13.5 6.5v5A1.5 1.5 0 0 1 12 13H3.5A1.5 1.5 0 0 1 2 11.5z"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.3"
                        stroke-linejoin="round"
                      />
                    </svg>
                    <svg
                      v-else
                      class="config-open-icon"
                      viewBox="0 0 16 16"
                      aria-hidden="true"
                    >
                      <path
                        d="M9 2.5H4.5a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V6z"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.3"
                        stroke-linejoin="round"
                      />
                      <path
                        d="M9 2.5V6h3.5"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.3"
                        stroke-linejoin="round"
                      />
                    </svg>
                  </button>

                  <div v-if="entry.items.length" class="config-items">
                    <template v-for="item in entry.items" :key="item">
                      <button
                        v-if="entry.kind === 'dir'"
                        type="button"
                        class="config-item config-item-btn"
                        :data-path="joinPath(entry.path, item)"
                        :title="`打开：${joinPath(entry.path, item)}`"
                        @click="openConfigItem(entry, item)"
                      >
                        {{ item }}
                      </button>
                      <span v-else class="config-item">
                        {{ item }}
                      </span>
                    </template>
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

      <section class="block">
        <div class="block-head">
          <h2 class="block-title">会话列表</h2>
          <div v-if="agent.installed" class="block-tools">
            <span v-if="sessionGroups && sessionGroups.length" class="block-count">
              共 {{ totalSessionCount }} 条 · 横跨 {{ sessionGroups.length }} 个项目
            </span>
            <button
              type="button"
              class="section-refresh-btn"
              :disabled="sessionLoading"
              @click="emit('reload-sessions')"
            >
              <svg
                class="section-refresh-icon"
                :class="{ spinning: sessionLoading }"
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
              <span>{{ sessionLoading ? "读取中…" : "刷新" }}</span>
            </button>
          </div>
        </div>

        <div v-if="!agent.installed" class="empty project-empty">
          <svg class="empty-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path
              d="M4 6.5A2.5 2.5 0 0 1 6.5 4h11A2.5 2.5 0 0 1 20 6.5v7A2.5 2.5 0 0 1 17.5 16H11l-4 3v-3H6.5A2.5 2.5 0 0 1 4 13.5z"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linejoin="round"
            />
            <path
              d="M8.5 9.25h7M8.5 12h4.5"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
            />
          </svg>
          <p class="empty-title">未安装 {{ agent.name }}</p>
          <p class="empty-desc">安装后可查看该 Agent 跨项目的历史会话</p>
        </div>

        <div v-else-if="sessionError" class="banner project-banner" role="alert">
          <span class="banner-text">读取失败：{{ sessionError }}</span>
          <button
            type="button"
            class="banner-action"
            @click="emit('reload-sessions')"
          >
            重试
          </button>
        </div>

        <div v-else-if="!sessionGroups" class="project-state">
          <span class="spinner project-spinner" aria-hidden="true"></span>
          <span>正在读取历史会话…</span>
        </div>

        <div
          v-else-if="sessionGroups.length"
          class="session-groups"
        >
          <div
            v-for="group in sessionGroups"
            :key="group.projectPath"
            class="session-group"
          >
            <button
              type="button"
              class="session-group-head"
              :data-path="group.projectPath"
              :aria-expanded="isProjectExpanded(group.projectPath)"
              @click="toggleProject(group.projectPath)"
            >
              <svg
                class="session-chevron"
                :class="{ expanded: isProjectExpanded(group.projectPath) }"
                viewBox="0 0 16 16"
                aria-hidden="true"
              >
                <path
                  d="M6 3.5 10.5 8 6 12.5"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.5"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                />
              </svg>
              <code class="session-project-path" :title="group.projectPath">
                {{ group.projectPath }}
              </code>
              <span class="session-group-count">
                {{ group.sessions.length }} 个会话
              </span>
            </button>

            <template v-if="isProjectExpanded(group.projectPath)">
              <ul class="session-list">
                <li
                  v-for="session in visibleSessions(group)"
                  :key="session.sessionId"
                  class="session-card"
                  role="button"
                  tabindex="0"
                  title="查看会话详情"
                  @click="openSessionDetail(session)"
                  @keydown.enter.self="openSessionDetail(session)"
                  @keydown.space.prevent.self="openSessionDetail(session)"
                >
                  <p class="session-summary" :title="session.summary">
                    {{ session.summary || "（无摘要）" }}
                  </p>
                  <div class="session-meta">
                    <span
                      class="session-meta-item"
                      :title="formatSessionTimeFull(session.updatedAt)"
                    >
                      {{ formatSessionTime(session.updatedAt) }}
                    </span>
                    <span class="session-meta-item">
                      {{ session.turnCount }} 轮
                    </span>
                    <button
                      type="button"
                      class="session-id-btn"
                      :class="{
                        copied: copiedSessionId === session.sessionId,
                      }"
                      :title="`点击复制会话 ID：${session.sessionId}`"
                      @click.stop="copySessionId(session.sessionId)"
                    >
                      <code class="session-id-text">
                        {{ session.sessionId }}
                      </code>
                      <span class="session-copy-label">
                        {{ copiedSessionId === session.sessionId ? "已复制" : "复制" }}
                      </span>
                    </button>
                  </div>
                </li>
              </ul>
              <button
                v-if="remainingSessions(group) > 0"
                type="button"
                class="session-more-btn"
                @click="showMoreSessions(group)"
              >
                查看更多（还有 {{ remainingSessions(group) }} 条）
              </button>
            </template>
          </div>
        </div>

        <div v-else class="empty project-empty">
          <svg class="empty-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path
              d="M4 6.5A2.5 2.5 0 0 1 6.5 4h11A2.5 2.5 0 0 1 20 6.5v7A2.5 2.5 0 0 1 17.5 16H11l-4 3v-3H6.5A2.5 2.5 0 0 1 4 13.5z"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linejoin="round"
            />
            <path
              d="M9 10.5h6"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
            />
          </svg>
          <p class="empty-title">未检测到 {{ agent.name }} 的历史会话</p>
          <p class="empty-desc">已检查本机所有项目的会话存储位置</p>
        </div>
      </section>
    </template>

    <div v-else class="state">
      <p>请选择左侧的 Agent 查看本机详情</p>
    </div>

    <div
      v-if="pathMenu"
      class="path-menu-layer"
      @pointerdown="closePathMenu"
      @contextmenu.prevent="closePathMenu"
      @wheel.prevent
    >
      <div
        class="path-menu"
        role="menu"
        :style="{ left: `${pathMenu.x}px`, top: `${pathMenu.y}px` }"
        @pointerdown.stop
      >
        <button type="button" class="path-menu-item" role="menuitem" @click="copyPath">
          复制路径
        </button>
      </div>
    </div>

    <SessionDetailModal
      v-if="activeSession"
      :agent-id="activeSession.agentId"
      :session="activeSession.session"
      @close="closeSessionDetail"
    />
  </div>
</template>

<style scoped>
.detail {
  width: 80%;
  margin-inline: auto;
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

.install-path-btn {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--code-bg);
  text-align: left;
  transition: background-color 0.15s ease;
}

.install-path-btn:hover {
  background: var(--selected);
}

.install-path-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.install-path-btn:hover .install-path,
.install-path-btn:hover .config-open-icon {
  color: var(--accent);
}

.install-path {
  flex: 1;
  min-width: 0;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--text);
  word-break: break-all;
  transition: color 0.15s ease;
}

.install-meta {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-3);
  word-break: break-all;
}

.meta-link-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 100%;
  padding: 0;
  color: inherit;
  vertical-align: bottom;
  transition: color 0.15s ease;
}

.meta-link-btn .meta-code {
  word-break: break-all;
}

.meta-link-btn .config-open-icon {
  width: 12px;
  height: 12px;
}

.meta-link-btn:hover,
.meta-link-btn:hover .meta-code {
  color: var(--accent);
}

.meta-link-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
  border-radius: 4px;
}

.meta-code {
  font-size: 11.5px;
  color: var(--text-2);
  transition: color 0.15s ease;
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

.config-item-btn {
  transition: background-color 0.15s ease, color 0.15s ease;
}

.config-item-btn:hover {
  background: var(--selected);
  color: var(--accent);
}

.config-item-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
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

.block-tools {
  display: flex;
  align-items: center;
  gap: 10px;
}

.section-refresh-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-3);
  transition: color 0.15s ease;
}

.section-refresh-btn:hover:not(:disabled) {
  color: var(--accent);
}

.section-refresh-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
  border-radius: 4px;
}

.section-refresh-btn:disabled {
  opacity: 0.6;
}

.section-refresh-icon {
  width: 12px;
  height: 12px;
}

.section-refresh-icon.spinning {
  animation: spin 0.9s linear infinite;
}

.session-groups {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.session-group {
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 1px 2px rgba(16, 24, 40, 0.03);
  overflow: hidden;
}

.session-group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 11px 14px;
  text-align: left;
  transition: background-color 0.15s ease;
}

.session-group-head:hover {
  background: var(--hover);
}

.session-group-head:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

.session-chevron {
  flex: none;
  width: 14px;
  height: 14px;
  color: var(--text-3);
  transition: transform 0.15s ease;
}

.session-chevron.expanded {
  transform: rotate(90deg);
}

.session-project-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--text);
}

.session-group-count {
  flex: none;
  font-size: 11.5px;
  color: var(--text-3);
}

.session-list {
  list-style: none;
  margin: 0;
  padding: 10px 10px 4px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  border-top: 1px solid var(--border);
}

.session-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 9px;
  background: var(--code-bg);
  cursor: pointer;
  transition: background-color 0.15s ease, box-shadow 0.15s ease;
}

.session-card:hover {
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
}

.session-card:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.session-summary {
  margin: 0;
  font-size: 13px;
  line-height: 1.55;
  color: var(--text);
  word-break: break-word;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.session-meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 12px;
  font-size: 11.5px;
  color: var(--text-3);
}

.session-meta-item {
  flex: none;
}

.session-id-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  max-width: 100%;
  margin-left: auto;
  padding: 2px 6px;
  border-radius: 6px;
  color: var(--text-3);
  transition: background-color 0.15s ease, color 0.15s ease;
}

.session-id-btn:hover {
  background: var(--hover);
  color: var(--text-2);
}

.session-id-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.session-id-btn.copied {
  color: var(--ok);
}

.session-id-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11px;
}

.session-copy-label {
  flex: none;
  font-size: 11px;
}

.session-more-btn {
  display: block;
  width: calc(100% - 20px);
  height: 30px;
  margin: 8px 10px 10px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  font-size: 12px;
  color: var(--text-2);
  transition: border-color 0.15s ease, color 0.15s ease;
}

.session-more-btn:hover {
  border-color: var(--text-3);
  color: var(--text);
}

.session-more-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.path-menu-layer {
  position: fixed;
  inset: 0;
  z-index: 1000;
}

.path-menu {
  position: fixed;
  min-width: 96px;
  padding: 4px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  box-shadow: 0 8px 24px rgba(16, 24, 40, 0.16);
}

.path-menu-item {
  display: block;
  width: 100%;
  padding: 6px 10px;
  border-radius: 6px;
  text-align: left;
  font-size: 12.5px;
  color: var(--text);
  transition: background-color 0.12s ease, color 0.12s ease;
}

.path-menu-item:hover,
.path-menu-item:focus-visible {
  background: var(--selected);
  color: var(--accent);
  outline: none;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
