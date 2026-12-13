import React, { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { AppShell, type NavTab } from './components/layout/AppShell';
import { ProfileTable } from './components/profiles/ProfileTable';
import { ProfileModal } from './components/profiles/ProfileModal';
import { BulkCreateModal } from './components/profiles/BulkCreateModal';
import { UserNameModal } from './components/user/UserNameModal';
import { ProxyView } from './components/proxies/ProxyView';
import { AutomationView } from './components/automation/AutomationView';
import { SynchronizerView } from './components/synchronizer/SynchronizerView';
import { SettingsView } from './components/settings/SettingsView';
import { ActivityView } from './components/settings/ActivityView';
import { useProfileStore } from './stores/profileStore';
import { useProxyStore } from './stores/proxyStore';
import { useUIStore } from './stores/uiStore';
import type { Profile } from './types/profile';
import { Puzzle } from 'lucide-react';

export function App() {
  const [currentTab, setCurrentTab] = useState<NavTab>('profiles');
  const { loadProfiles, syncProfilesSilent, applyExternalProfileUpdates } = useProfileStore();
  const hasRunningProfiles = useProfileStore((state) =>
    state.profiles.some((p) => p.status === 'running' || p.status === 'stopping')
  );
  const { loadProxies } = useProxyStore();

  useEffect(() => {
    // Attempt loading initial data from Tauri backend
    loadProfiles().catch((err) => console.log('Tauri IPC init loadProfiles:', err));
    loadProxies().catch((err) => console.log('Tauri IPC init loadProxies:', err));
    useUIStore.getState().syncGuardianToBackend();
  }, [loadProfiles, loadProxies]);

  // Real-time event listener when any Chromium profile window is closed manually via X
  useEffect(() => {
    let unlistenFn: (() => void) | null = null;
    let disposed = false;

    listen<Profile[]>('profiles-updated', (event) => {
      if (Array.isArray(event.payload) && event.payload.length > 0) {
        applyExternalProfileUpdates(event.payload);
      } else {
        void syncProfilesSilent();
      }
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenFn = unlisten;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      if (unlistenFn) unlistenFn();
    };
  }, [applyExternalProfileUpdates, syncProfilesSilent]);

  // Lightweight fallback sync on window focus and while any profile is marked active
  useEffect(() => {
    if (!hasRunningProfiles) return;
    const onFocus = () => {
      void syncProfilesSilent();
    };
    window.addEventListener('focus', onFocus);
    const intervalId = window.setInterval(() => {
      void syncProfilesSilent();
    }, 2000);
    return () => {
      window.removeEventListener('focus', onFocus);
      window.clearInterval(intervalId);
    };
  }, [hasRunningProfiles, syncProfilesSilent]);

  return (
    <AppShell currentTab={currentTab} onTabChange={setCurrentTab}>
      {currentTab === 'profiles' && <ProfileTable />}
      {currentTab === 'proxies' && <ProxyView />}
      {currentTab === 'automation' && <AutomationView />}
      {currentTab === 'synchronizer' && <SynchronizerView />}
      {currentTab === 'activity' && <ActivityView />}
      {currentTab === 'settings' && <SettingsView />}
      {currentTab === 'extensions' && (
        <div className="flex flex-col items-center justify-center h-full text-muted-foreground gap-3 p-8">
          <div className="w-16 h-16 rounded-2xl bg-card border border-border flex items-center justify-center shadow-lg animate-float">
            <Puzzle className="w-8 h-8 text-primary" />
          </div>
          <h3 className="text-sm font-semibold text-foreground">Browser Extension Manager</h3>
          <p className="text-xs text-muted-foreground max-w-sm text-center">
            Install and manage unpacked extensions or CRX packages globally across all profile instances.
          </p>
        </div>
      )}

      {/* Global Modals */}
      <ProfileModal />
      <BulkCreateModal />
      <UserNameModal />
    </AppShell>
  );
}

export default App;
