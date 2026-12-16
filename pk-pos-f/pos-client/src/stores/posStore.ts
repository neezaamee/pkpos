import { defineStore } from 'pinia';
import { ref } from 'vue';
import type { PosSettings, RegisterShift } from '../types/pos';
import { getSettings, getPendingOutboxCount, getActiveShift } from '../services/posService';

export const usePosStore = defineStore('pos', () => {
  const settings = ref<PosSettings | null>(null);
  const currentShift = ref<RegisterShift | null>(null);
  const pendingOutboxCount = ref<number>(0);

  async function refreshSettings() {
    settings.value = await getSettings();
    return settings.value;
  }

  async function refreshPendingCount() {
    pendingOutboxCount.value = await getPendingOutboxCount();
    return pendingOutboxCount.value;
  }

  async function refreshShift() {
    const res = await getActiveShift();
    currentShift.value = res.active ? (res.session ?? null) : null;
    return currentShift.value;
  }

  return {
    settings,
    currentShift,
    pendingOutboxCount,
    refreshSettings,
    refreshPendingCount,
    refreshShift,
  };
});
