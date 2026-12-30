<script lang="ts">
  import type { FullSettingsTab } from '../../lib/api/settings-api.js';
  import type { SettingsTab } from '../../lib/types/hive.js';
  import AiVoiceKnowledgeTabs from './AiVoiceKnowledgeTabs.svelte';
  import DesignTab from './DesignTab.svelte';
  import GeneralDevicesTabs from './GeneralDevicesTabs.svelte';
  import RulesVaultTab from './RulesVaultTab.svelte';
  const TABS: Array<[FullSettingsTab, string]> = [['general', 'General'], ['devices', 'Devices'], ['ai', 'AI Subscriptions'], ['voice', 'Voice'], ['design', 'Design'], ['rules', 'Rules & Vault'], ['knowledge', 'Knowledge'], ['advanced', 'Advanced']];
  const normTab = (raw: string): FullSettingsTab => raw === 'proposals' ? 'rules' : (TABS.some(([id]) => id === raw) ? (raw as FullSettingsTab) : 'general');
  let { tab, focus = '', devMode, ontab, ondevmode }: { tab: SettingsTab | FullSettingsTab; focus?: string; devMode: boolean; ontab: (t: SettingsTab) => void; ondevmode: (n: boolean) => void } = $props();
  let localTab = $state<FullSettingsTab | null>(null), lastProp = $state('');
  const propKey = $derived(`${tab}|${focus}`);
  const activeTab = $derived(localTab && lastProp === propKey ? localTab : normTab(tab));
  const selectTab = (id: FullSettingsTab): void => { localTab = id; lastProp = propKey; ontab(id as SettingsTab); };
</script>
<div class="col-wrap" data-view="settings">
  <div class="tab-strip" role="tablist" aria-label="Settings sections">
    {#each TABS as [id, label] (id)}<button type="button" role="tab" class={['tab-btn', activeTab === id && 'active']} data-settings-tab={id} aria-selected={activeTab === id} onclick={() => selectTab(id)}>{label}</button>{/each}
  </div>
  {#if activeTab === 'general' || activeTab === 'devices'}<GeneralDevicesTabs tab={activeTab} {focus} {devMode} {ondevmode} />
  {:else if activeTab === 'design'}<DesignTab {devMode} />
  {:else if activeTab === 'rules'}<RulesVaultTab {focus} {devMode} showProposalsFirst={tab === 'proposals'} />
  {:else}<AiVoiceKnowledgeTabs tab={activeTab} {focus} {devMode} />{/if}
</div>
