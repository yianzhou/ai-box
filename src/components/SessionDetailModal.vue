<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";
import { invoke } from "@tauri-apps/api/core";
import type { SessionDetailPage, SessionSummary, SessionTurn } from "../types";

const TURN_PAGE_SIZE = 15;

const props = defineProps<{
  agentId: string;
  session: SessionSummary;
}>();

const emit = defineEmits<{ (e: "close"): void }>();

const turns = ref<SessionTurn[]>([]);
const totalTurns = ref(0);
const hasMore = ref(false);
const nextOffset = ref(0);
const loading = ref(true);
const loadingMore = ref(false);
const loaded = ref(false);
const error = ref<string | null>(null);
let requestId = 0;

const panelRef = ref<HTMLElement | null>(null);
const closeBtnRef = ref<HTMLButtonElement | null>(null);
let previousFocus: HTMLElement | null = null;

const displayTitle = computed(() => props.session.summary || "（无摘要）");
const displayTurnCount = computed(() =>
  loaded.value ? totalTurns.value : props.session.turnCount,
);
const remainingTurns = computed(() =>
  Math.max(totalTurns.value - turns.value.length, 0),
);
const turnViews = computed(() =>
  turns.value.map((turn) => ({ turn, stats: computeTurnStats(turn) })),
);

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

function formatDateTime(ms: number): string {
  if (!ms) return "未知时间";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "未知时间";
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

interface ToolUsage {
  name: string;
  count: number;
}

interface TurnStats {
  toolCalls: number;
  reasoning: number;
  replies: number;
  toolErrors: number;
  durationMs: number;
  toolUsage: ToolUsage[];
}

function computeTurnStats(turn: SessionTurn): TurnStats {
  let toolCalls = 0;
  let reasoning = 0;
  let replies = 0;
  let toolErrors = 0;
  let lastTimestamp = 0;
  const usage = new Map<string, number>();

  for (const event of turn.events) {
    if (event.kind === "tool") {
      toolCalls += 1;
      const name = event.name?.trim() || "未知工具";
      usage.set(name, (usage.get(name) ?? 0) + 1);
      if (event.status && event.status !== "completed") {
        toolErrors += 1;
      }
    } else if (event.kind === "reasoning") {
      reasoning += 1;
    } else if (event.kind === "text") {
      replies += 1;
    }
    if (event.timestamp > lastTimestamp) {
      lastTimestamp = event.timestamp;
    }
  }

  const durationMs =
    turn.userTime > 0 && lastTimestamp > turn.userTime
      ? lastTimestamp - turn.userTime
      : 0;
  const toolUsage = Array.from(usage, ([name, count]) => ({
    name,
    count,
  })).sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));

  return {
    toolCalls,
    reasoning,
    replies,
    toolErrors,
    durationMs,
    toolUsage,
  };
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} 毫秒`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)} 秒`;
  const totalSeconds = Math.round(seconds);
  const minutes = Math.floor(totalSeconds / 60);
  const rest = totalSeconds % 60;
  return `${minutes} 分 ${pad(rest)} 秒`;
}

async function loadPage(offset: number, append: boolean) {
  const currentRequest = ++requestId;
  if (append) {
    loadingMore.value = true;
  } else {
    loading.value = true;
  }
  error.value = null;
  try {
    const page = await invoke<SessionDetailPage>("get_session_detail", {
      agentId: props.agentId,
      sessionId: props.session.sessionId,
      projectPath: props.session.projectPath,
      offset,
      limit: TURN_PAGE_SIZE,
    });
    if (currentRequest !== requestId) return;
    loaded.value = true;
    totalTurns.value = page.totalTurns;
    hasMore.value = page.hasMore;
    nextOffset.value = page.nextOffset;
    turns.value = append ? [...turns.value, ...page.turns] : page.turns;
  } catch (err) {
    if (currentRequest !== requestId) return;
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (currentRequest === requestId) {
      loading.value = false;
      loadingMore.value = false;
    }
  }
}

function resetAndLoad() {
  turns.value = [];
  totalTurns.value = 0;
  hasMore.value = false;
  nextOffset.value = 0;
  loaded.value = false;
  loading.value = true;
  loadingMore.value = false;
  error.value = null;
  void loadPage(0, false);
}

function loadMore() {
  if (loadingMore.value || !hasMore.value) return;
  void loadPage(nextOffset.value, true);
}

function retry() {
  if (turns.value.length) {
    void loadPage(nextOffset.value, true);
  } else {
    void loadPage(0, false);
  }
}

function focusableElements(): HTMLElement[] {
  if (!panelRef.value) return [];
  return Array.from(
    panelRef.value.querySelectorAll<HTMLElement>(
      'button:not([disabled]), summary, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
    ),
  );
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
    return;
  }
  if (event.key !== "Tab") return;
  const focusable = focusableElements();
  if (!focusable.length) {
    event.preventDefault();
    panelRef.value?.focus();
    return;
  }
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  const active = document.activeElement as HTMLElement | null;
  if (event.shiftKey) {
    if (active === first || !panelRef.value?.contains(active)) {
      event.preventDefault();
      last.focus();
    }
  } else if (active === last || !panelRef.value?.contains(active)) {
    event.preventDefault();
    first.focus();
  }
}

watch(
  () =>
    `${props.agentId}\u0000${props.session.sessionId}\u0000${props.session.projectPath}`,
  () => resetAndLoad(),
);

onMounted(() => {
  previousFocus = document.activeElement as HTMLElement | null;
  window.addEventListener("keydown", onKeydown);
  resetAndLoad();
  void nextTick(() => closeBtnRef.value?.focus());
});

onBeforeUnmount(() => {
  requestId += 1;
  window.removeEventListener("keydown", onKeydown);
  if (previousFocus?.isConnected) {
    previousFocus.focus();
  }
});
</script>

<template>
  <Teleport to="body">
    <div
      class="modal-backdrop"
      @mousedown.self="emit('close')"
      @wheel.self.prevent
    >
      <section
        ref="panelRef"
        class="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="session-detail-title"
        tabindex="-1"
      >
        <header class="modal-head">
          <div class="modal-heading">
            <span class="modal-caption">会话详情</span>
            <h2
              id="session-detail-title"
              class="modal-title"
              :title="displayTitle"
            >
              {{ displayTitle }}
            </h2>
          </div>
          <button
            ref="closeBtnRef"
            type="button"
            class="close-btn"
            aria-label="关闭会话详情"
            @click="emit('close')"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path
                d="M4 4l8 8M12 4l-8 8"
                fill="none"
                stroke="currentColor"
                stroke-width="1.6"
                stroke-linecap="round"
              />
            </svg>
          </button>
        </header>

        <dl class="meta">
          <div class="meta-item wide">
            <dt>项目</dt>
            <dd>
              <code class="meta-code">{{ session.projectPath }}</code>
            </dd>
          </div>
          <div class="meta-item wide">
            <dt>会话 ID</dt>
            <dd>
              <code class="meta-code">{{ session.sessionId }}</code>
            </dd>
          </div>
          <div class="meta-item">
            <dt>更新时间</dt>
            <dd>{{ formatDateTime(session.updatedAt) }}</dd>
          </div>
          <div class="meta-item">
            <dt>轮次</dt>
            <dd>{{ displayTurnCount }} 轮</dd>
          </div>
        </dl>

        <div class="modal-body">
          <div v-if="loading" class="state">
            <span class="spinner" aria-hidden="true"></span>
            <span>正在读取会话内容…</span>
          </div>

          <div v-else-if="error && !turns.length" class="error-box" role="alert">
            <p class="error-text">读取失败：{{ error }}</p>
            <button type="button" class="retry-btn" @click="retry">重试</button>
          </div>

          <div v-else-if="!turns.length" class="empty-box">
            <p class="empty-title">未找到可展示的消息内容</p>
            <p class="empty-desc">
              该会话可能只保存了摘要信息，或消息记录已被清理。
            </p>
          </div>

          <template v-else>
            <ol class="turns">
              <li
                v-for="{ turn, stats } in turnViews"
                :key="turn.index"
                class="turn"
              >
                <div class="turn-head">
                  <span class="role-badge role-badge-user">用户</span>
                  <span class="turn-index">#{{ turn.index }}</span>
                  <span v-if="turn.userTime" class="turn-time">
                    {{ formatDateTime(turn.userTime) }}
                  </span>
                </div>
                <p v-if="turn.userText" class="user-text">{{ turn.userText }}</p>

                <div class="turn-stats">
                  <span class="stat-chip">
                    工具调用
                    <strong>{{ stats.toolCalls }}</strong>
                    次
                  </span>
                  <span class="stat-chip">
                    思考过程
                    <strong>{{ stats.reasoning }}</strong>
                    次
                  </span>
                  <span class="stat-chip">
                    文本回复
                    <strong>{{ stats.replies }}</strong>
                    段
                  </span>
                  <span
                    v-if="stats.toolErrors"
                    class="stat-chip stat-chip-danger"
                  >
                    工具异常
                    <strong>{{ stats.toolErrors }}</strong>
                    次
                  </span>
                  <span v-if="stats.durationMs" class="stat-chip">
                    耗时
                    <strong>{{ formatDuration(stats.durationMs) }}</strong>
                  </span>
                </div>

                <div v-if="stats.toolUsage.length" class="tool-usage">
                  <span class="tool-usage-label">工具明细</span>
                  <span
                    v-for="item in stats.toolUsage"
                    :key="item.name"
                    class="tool-usage-item"
                  >
                    <code class="tool-usage-name">{{ item.name }}</code>
                    <span class="tool-usage-count">×{{ item.count }}</span>
                  </span>
                </div>

                <div
                  v-for="(event, eventIndex) in turn.events"
                  :key="eventIndex"
                  class="event"
                >
                  <template v-if="event.kind === 'text'">
                    <div class="event-head">
                      <span class="role-badge role-badge-assistant">助手</span>
                    </div>
                    <p class="assistant-text">{{ event.text }}</p>
                  </template>

                  <details v-else-if="event.kind === 'reasoning'" class="fold">
                    <summary class="fold-summary">
                      <svg
                        class="fold-chevron"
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
                      <span class="fold-title">思考过程</span>
                    </summary>
                    <pre class="fold-content">{{ event.text }}</pre>
                  </details>

                  <details v-else class="fold">
                    <summary class="fold-summary">
                      <svg
                        class="fold-chevron"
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
                      <span class="fold-title">工具调用</span>
                      <code class="tool-name">
                        {{ event.name || "未知工具" }}
                      </code>
                      <span
                        v-if="event.status && event.status !== 'completed'"
                        class="tool-status"
                      >
                        {{ event.status }}
                      </span>
                    </summary>
                    <div class="fold-body">
                      <template v-if="event.arguments">
                        <div>
                          <div class="fold-label">参数</div>
                          <pre class="fold-content fold-code">{{
                            event.arguments
                          }}</pre>
                        </div>
                      </template>
                      <template v-if="event.result">
                        <div>
                          <div class="fold-label">结果</div>
                          <pre class="fold-content fold-code">{{
                            event.result
                          }}</pre>
                        </div>
                      </template>
                      <p
                        v-if="!event.arguments && !event.result"
                        class="fold-empty"
                      >
                        未记录到参数或结果
                      </p>
                    </div>
                  </details>
                </div>

                <p
                  v-if="!turn.userText && !turn.events.length"
                  class="turn-empty"
                >
                  这一段没有可展示的内容
                </p>
              </li>
            </ol>

            <div v-if="error" class="more-error" role="alert">
              <span>加载更多失败：{{ error }}</span>
              <button type="button" class="link-btn" @click="retry">
                重试
              </button>
            </div>

            <button
              v-if="hasMore"
              type="button"
              class="more-btn"
              :disabled="loadingMore"
              @click="loadMore"
            >
              {{
                loadingMore
                  ? "加载中…"
                  : `加载更多（还有 ${remainingTurns} 轮）`
              }}
            </button>
            <p v-else class="all-loaded">已显示全部 {{ totalTurns }} 轮</p>
          </template>
        </div>
      </section>
    </div>
  </Teleport>
</template>

<style scoped>
.modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 1000;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: rgba(15, 20, 30, 0.45);
}

.modal {
  width: min(1100px, 100%);
  max-height: min(900px, calc(100vh - 48px));
  display: flex;
  flex-direction: column;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 24px 64px rgba(10, 15, 25, 0.3);
  overflow: hidden;
  outline: none;
}

.modal-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 16px 18px 10px;
  background: var(--panel);
}

.modal-heading {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.modal-caption {
  font-size: 11.5px;
  font-weight: 500;
  color: var(--text-3);
  letter-spacing: 0.02em;
}

.modal-title {
  margin: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 15px;
  font-weight: 600;
  line-height: 1.4;
  color: var(--text);
}

.close-btn {
  flex: none;
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 8px;
  color: var(--text-3);
  transition: background-color 0.15s ease, color 0.15s ease;
}

.close-btn:hover {
  background: var(--hover);
  color: var(--text);
}

.close-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.close-btn svg {
  width: 14px;
  height: 14px;
}

.meta {
  margin: 0;
  padding: 0 18px 14px;
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 8px 18px;
  background: var(--panel);
}

.meta-item {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.meta-item.wide {
  grid-column: 1 / -1;
}

.meta dt {
  font-size: 11px;
  font-weight: 500;
  color: var(--text-3);
}

.meta dd {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-2);
  word-break: break-all;
}

.meta-code {
  font-size: 11.5px;
  color: var(--text-2);
  word-break: break-all;
}

.modal-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 18px 18px;
  background: var(--bg);
  border-top: 1px solid var(--border);
}

.state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 44px 16px;
  color: var(--text-3);
  font-size: 13px;
}

.spinner {
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 2px solid var(--border);
  border-top-color: var(--accent);
  animation: spin 0.8s linear infinite;
}

.error-box {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 10px;
  padding: 14px 16px;
  border-radius: 10px;
  background: var(--danger-soft);
  color: var(--danger);
  font-size: 13px;
}

.error-text {
  margin: 0;
  word-break: break-word;
}

.retry-btn {
  height: 28px;
  padding: 0 12px;
  border-radius: 7px;
  background: var(--danger);
  color: #ffffff;
  font-size: 12px;
  font-weight: 500;
}

.retry-btn:hover {
  opacity: 0.88;
}

.retry-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}

.empty-box {
  padding: 40px 16px;
  text-align: center;
}

.empty-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--text);
}

.empty-desc {
  margin: 5px 0 0;
  font-size: 12.5px;
  color: var(--text-3);
}

.turns {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.turn {
  padding: 12px 14px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: 0 1px 2px rgba(16, 24, 40, 0.03);
}

.turn-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}

.role-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.6;
}

.role-badge-user {
  background: var(--selected);
  color: var(--accent);
}

.role-badge-assistant {
  background: var(--muted-soft);
  color: var(--text-2);
}

.turn-index {
  font-size: 11px;
  color: var(--text-3);
}

.turn-time {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-3);
}

.user-text {
  margin: 0;
  font-size: 13px;
  line-height: 1.6;
  color: var(--text);
  white-space: pre-wrap;
  word-break: break-word;
}

.turn-stats {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-top: 9px;
}

.stat-chip {
  display: inline-flex;
  align-items: baseline;
  gap: 3px;
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--muted-soft);
  color: var(--text-2);
  font-size: 11px;
  line-height: 1.7;
  white-space: nowrap;
}

.stat-chip strong {
  font-weight: 600;
  color: var(--text);
}

.stat-chip-danger {
  background: var(--danger-soft);
  color: var(--danger);
}

.stat-chip-danger strong {
  color: var(--danger);
}

.tool-usage {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 5px 8px;
  margin-top: 7px;
}

.tool-usage-label {
  font-size: 11px;
  font-weight: 500;
  color: var(--text-3);
}

.tool-usage-item {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 7px;
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--panel);
  font-size: 11px;
  line-height: 1.6;
  color: var(--text-2);
}

.tool-usage-name {
  font-size: 11px;
  color: var(--text-2);
  word-break: break-all;
}

.tool-usage-count {
  flex: none;
  font-weight: 600;
  color: var(--text);
}

.event {
  margin-top: 10px;
}

.event-head {
  margin-bottom: 4px;
}

.assistant-text {
  margin: 0;
  font-size: 13px;
  line-height: 1.65;
  color: var(--text);
  white-space: pre-wrap;
  word-break: break-word;
}

.fold {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--code-bg);
  overflow: hidden;
}

.fold-summary {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 7px 10px;
  font-size: 12px;
  color: var(--text-2);
  cursor: pointer;
  user-select: none;
  list-style: none;
}

.fold-summary::-webkit-details-marker {
  display: none;
}

.fold-summary:hover {
  color: var(--text);
}

.fold-summary:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
  border-radius: 8px;
}

.fold[open] > .fold-summary {
  border-bottom: 1px solid var(--border);
}

.fold-chevron {
  flex: none;
  width: 12px;
  height: 12px;
  color: var(--text-3);
  transition: transform 0.15s ease;
}

.fold[open] .fold-chevron {
  transform: rotate(90deg);
}

.fold-title {
  flex: none;
  font-weight: 500;
}

.tool-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--muted-soft);
  color: var(--text-2);
  font-size: 11px;
  line-height: 1.5;
}

.tool-status {
  flex: none;
  margin-left: auto;
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--danger-soft);
  color: var(--danger);
  font-size: 11px;
  line-height: 1.5;
}

.fold-content {
  margin: 0;
  padding: 9px 10px;
  font-family: inherit;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-2);
  white-space: pre-wrap;
  word-break: break-word;
}

.fold-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 10px;
}

.fold-label {
  margin-bottom: 4px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-3);
}

.fold-body .fold-content {
  padding: 0;
  font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas,
    "Cascadia Mono", "Liberation Mono", monospace;
  font-size: 11.5px;
  line-height: 1.55;
}

.fold-empty {
  margin: 0;
  padding: 0 0 1px;
  font-size: 12px;
  color: var(--text-3);
}

.turn-empty {
  margin: 8px 0 0;
  font-size: 12px;
  color: var(--text-3);
}

.more-error {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-top: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--danger-soft);
  color: var(--danger);
  font-size: 12px;
  word-break: break-word;
}

.link-btn {
  flex: none;
  font-weight: 600;
  color: inherit;
  text-decoration: underline;
  text-underline-offset: 2px;
}

.more-btn {
  display: block;
  width: 100%;
  height: 34px;
  margin-top: 12px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  background: var(--panel);
  color: var(--text-2);
  font-size: 12.5px;
  transition: border-color 0.15s ease, color 0.15s ease;
}

.more-btn:hover:not(:disabled) {
  border-color: var(--text-3);
  color: var(--text);
}

.more-btn:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.more-btn:disabled {
  opacity: 0.65;
}

.all-loaded {
  margin: 12px 0 0;
  text-align: center;
  font-size: 11.5px;
  color: var(--text-3);
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
