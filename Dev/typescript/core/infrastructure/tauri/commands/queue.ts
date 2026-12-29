import { invoke } from '@tauri-apps/api/core';
import { listenToMainWindowEvent } from '../mainWindow.ts';
import type { QueueControl } from '#core/types/generated/QueueControl.ts';
import type { QueueEntry } from '#core/types/generated/QueueEntry.ts';
import type { QueueRequest } from '#core/types/generated/QueueRequest.ts';

export const queueEntries = () => invoke<QueueEntry[]>('queue_entries');
export const scheduleJob = (request: QueueRequest) => invoke<void>('schedule_job', { request });
export const controlQueuedJob = ({ id, version }: QueueEntry, action: QueueControl) =>
  invoke<void>('control_queued_job', { id, version, action });
export const onQueueChanged = (reload: () => void) => listenToMainWindowEvent('queue-changed', reload);
