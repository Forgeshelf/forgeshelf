import { HttpError, type Task } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';
import TasksView from '@/views/TasksView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

/** A stand-in for the browser's EventSource, driven by the test. */
class FakeStream {
  listeners = new Map<string, (e: MessageEvent) => void>();
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  readyState = 0;
  closed = false;
  addEventListener(type: string, fn: (e: MessageEvent) => void) {
    this.listeners.set(type, fn);
  }
  emit(type: string, data: unknown) {
    this.listeners.get(type)?.({ data: JSON.stringify(data) } as MessageEvent);
  }
  close() {
    this.closed = true;
  }
}

function task(id: string, overrides: Partial<Task> = {}): Task {
  return {
    id,
    kind: 'publish',
    status: 'succeeded',
    sourceId: null,
    startedAt: new Date(Date.now() - 60_000).toISOString(),
    finishedAt: new Date(Date.now() - 58_000).toISOString(),
    summary: '1 channels published, 0 failed',
    error: null,
    ...overrides,
  };
}

async function mountView(running: Task[], recent: Task[]) {
  const stream = new FakeStream();
  vi.spyOn(client, 'listTasks').mockResolvedValue({ running, recent });
  vi.spyOn(client, 'listSources').mockResolvedValue([{ id: 's1', owner: 'cli', repo: 'cli' } as never]);
  vi.spyOn(client, 'taskEvents').mockReturnValue(stream as unknown as EventSource);
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/tasks');
  const wrapper = mount(TasksView, {
    global: { plugins: [createVuetify(), i18n, router], stubs: { VDialog: Inline } },
  });
  await flushPromises();
  return { wrapper, stream };
}

describe('TasksView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    signInAs();
  });

  it('lists running and finished tasks', async () => {
    const { wrapper, stream } = await mountView(
      [task('r1', { kind: 'poll', status: 'running', sourceId: 's1', finishedAt: null, summary: null })],
      [task('f1'), task('f2', { kind: 'index', status: 'failed', summary: null, error: 'indexing failed: db' })]
    );
    stream.onopen?.();
    await flushPromises();
    expect(wrapper.get('[data-test="live"]').text()).toBe('Live');
    const r1 = wrapper.get('[data-test="task-r1"]').text();
    expect(r1).toContain('Poll');
    expect(r1).toContain('cli/cli');
    expect(r1).toContain('Running');
    expect(wrapper.get('[data-test="task-f1"]').text()).toContain('2 s');
    expect(wrapper.get('[data-test="task-f2"] [data-test="task-result"]').text()).toBe('indexing failed: db');
  });

  it('follows tasks and their logs live', async () => {
    const { wrapper, stream } = await mountView([], []);
    expect(wrapper.find('[data-test="no-tasks"]').exists()).toBe(true);
    const started = task('t1', { status: 'running', finishedAt: null, summary: null });
    stream.emit('task', started);
    await flushPromises();
    expect(wrapper.get('[data-test="task-t1"]').text()).toContain('Running');

    vi.spyOn(client, 'getTask').mockResolvedValue({ ...started, logs: [] });
    await wrapper.get('[data-test="task-t1"]').trigger('click');
    await flushPromises();
    stream.emit('log', { taskId: 't1', at: new Date().toISOString(), level: 'warn', message: 'publishing apt failed' });
    await flushPromises();
    expect(wrapper.get('[data-test="task-logs"]').text()).toContain('publishing apt failed');

    stream.emit('task', task('t1', { summary: '0 channels published, 1 failed' }));
    await flushPromises();
    expect(wrapper.get('[data-test="task-t1"]').text()).toContain('Done');
    expect(wrapper.findAll('[data-test="task-t1"]')).toHaveLength(1);

    // A round with nothing to do leaves no trace.
    stream.emit('task', task('t2', { status: 'running', finishedAt: null, summary: null }));
    stream.emit('task', task('t2', { summary: null }));
    await flushPromises();
    expect(wrapper.find('[data-test="task-t2"]').exists()).toBe(false);
  });

  it('closes the stream when leaving the page', async () => {
    const { wrapper, stream } = await mountView([], []);
    wrapper.unmount();
    expect(stream.closed).toBe(true);
  });

  it('reloads what was missed once reconnected', async () => {
    const { stream } = await mountView([], []);
    const listTasks = vi.mocked(client.listTasks);
    stream.onopen?.();
    await flushPromises();
    expect(listTasks).toHaveBeenCalledOnce();
    stream.onerror?.();
    stream.onopen?.();
    await flushPromises();
    expect(listTasks).toHaveBeenCalledTimes(2);
  });

  it('checks the session and opens a new stream when the server refuses it', async () => {
    const { wrapper, stream } = await mountView([], []);
    vi.useFakeTimers();
    try {
      const me = vi.spyOn(client, 'me').mockRejectedValue(new Error('HTTP 401'));
      const next = new FakeStream();
      const taskEvents = vi.mocked(client.taskEvents).mockReturnValue(next as unknown as EventSource);
      stream.readyState = 2;
      stream.onerror?.();
      await flushPromises();
      expect(me).toHaveBeenCalledOnce();
      expect(stream.closed).toBe(true);
      expect(taskEvents).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(5000);
      expect(taskEvents).toHaveBeenCalledTimes(2);

      // Opened again: what was missed is loaded.
      next.onopen?.();
      await flushPromises();
      expect(vi.mocked(client.listTasks)).toHaveBeenCalledTimes(2);
      wrapper.unmount();
      expect(next.closed).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens no stream to a user who may not see the tasks', async () => {
    signInAs({ sources: { s1: 'maintain' } });
    const taskEvents = vi.spyOn(client, 'taskEvents');
    vi.spyOn(client, 'listTasks').mockRejectedValue(new HttpError(403, 'forbidden'));
    vi.spyOn(client, 'listSources').mockResolvedValue([]);
    const router = createRouter({ history: createMemoryHistory(), routes });
    await router.push('/tasks');
    mount(TasksView, { global: { plugins: [createVuetify(), i18n, router] } });
    await flushPromises();
    expect(taskEvents).not.toHaveBeenCalled();
  });

  it('keeps opening a refused stream while the user may read the tasks', async () => {
    const auth = signInAs({ instance: 'read' });
    const { wrapper, stream } = await mountView([], []);
    vi.useFakeTimers();
    try {
      vi.spyOn(client, 'me').mockResolvedValue(auth.user!);
      const taskEvents = vi.mocked(client.taskEvents);
      let current = stream;
      for (let i = 0; i < 5; i++) {
        const next = new FakeStream();
        taskEvents.mockReturnValue(next as unknown as EventSource);
        current.readyState = 2;
        current.onerror?.();
        await flushPromises();
        await vi.advanceTimersByTimeAsync(60_000);
        current = next;
      }
      expect(taskEvents).toHaveBeenCalledTimes(6);
      expect(wrapper.text()).not.toContain('You do not have the rights');
    } finally {
      vi.useRealTimers();
    }
  });

  it('stops once the user may no longer read the tasks', async () => {
    const auth = signInAs({ instance: 'read' });
    const { wrapper, stream } = await mountView([task('f1')], []);
    vi.useFakeTimers();
    try {
      vi.spyOn(client, 'me').mockResolvedValue({ ...auth.user!, permissions: { instance: null, shelves: {}, sources: {} } });
      const taskEvents = vi.mocked(client.taskEvents);
      stream.readyState = 2;
      stream.onerror?.();
      await flushPromises();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(taskEvents).toHaveBeenCalledOnce();
      expect(auth.canReadInstance).toBe(false);
      expect(wrapper.find('[data-test="task-f1"]').exists()).toBe(false);
      expect(wrapper.text()).toContain('You do not have the rights');
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens the stream again for an instance reader it was refused to', async () => {
    const auth = signInAs({ instance: 'read' });
    const { wrapper, stream } = await mountView([], []);
    vi.useFakeTimers();
    try {
      vi.spyOn(client, 'me').mockResolvedValue(auth.user!);
      const next = new FakeStream();
      const taskEvents = vi.mocked(client.taskEvents).mockReturnValue(next as unknown as EventSource);
      stream.readyState = 2;
      stream.onerror?.();
      await flushPromises();
      expect(wrapper.get('[data-test="live"]').text()).toBe('Reconnecting…');
      await vi.advanceTimersByTimeAsync(5000);
      expect(taskEvents).toHaveBeenCalledTimes(2);
      next.onopen?.();
      await flushPromises();
      expect(wrapper.get('[data-test="live"]').text()).toBe('Live');
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens no stream when left during the first load', async () => {
    let answer: (tasks: { running: Task[]; recent: Task[] }) => void = () => {};
    vi.spyOn(client, 'listTasks').mockReturnValue(new Promise((resolve) => (answer = resolve)));
    vi.spyOn(client, 'listSources').mockResolvedValue([]);
    const taskEvents = vi.spyOn(client, 'taskEvents');
    const router = createRouter({ history: createMemoryHistory(), routes });
    await router.push('/tasks');
    const wrapper = mount(TasksView, { global: { plugins: [createVuetify(), i18n, router] } });
    wrapper.unmount();
    answer({ running: [], recent: [] });
    await flushPromises();
    expect(taskEvents).not.toHaveBeenCalled();
  });
});
