import React, { useState, useEffect, useCallback } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  AppWindow,
  ExternalLink,
  RefreshCw,
  X,
  Plus,
  Play,
  AlertCircle,
} from 'lucide-react';
import { cn } from '../../lib/utils';
import type { Profile } from '../../types/profile';

interface BrowserTabInfo {
  targetId: string;
  title: string;
  url: string;
}

interface ProfileTabsPanelProps {
  profile: Profile;
  onStartProfile: (id: string) => Promise<void>;
}

const QUICK_CHECKS = [
  { label: 'scamalytics.com/ip', url: 'https://scamalytics.com/ip' },
  { label: 'whoer.net', url: 'https://whoer.net/' },
  { label: 'browserleaks/ip', url: 'https://browserleaks.com/ip' },
  { label: 'pixelscan.net', url: 'https://pixelscan.net/' },
  { label: 'creepjs', url: 'https://abrahamjuliot.github.io/creepjs/' },
];

export const ProfileTabsPanel: React.FC<ProfileTabsPanelProps> = ({
  profile,
  onStartProfile,
}) => {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [urlInput, setUrlInput] = useState('');
  const [isLoading, setIsLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const isRunning = profile.status === 'running';

  const loadTabs = useCallback(async () => {
    if (!isRunning) {
      setTabs([]);
      return;
    }
    setIsLoading(true);
    try {
      const list = await invoke<BrowserTabInfo[]>('get_profile_tabs', { id: profile.id });
      setTabs(Array.isArray(list) ? list : []);
      setErrorMsg(null);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setIsLoading(false);
    }
  }, [profile.id, isRunning]);

  useEffect(() => {
    if (!isRunning) return;
    let cancelled = false;
    invoke<BrowserTabInfo[]>('get_profile_tabs', { id: profile.id })
      .then((list) => {
        if (!cancelled) {
          setTabs(Array.isArray(list) ? list : []);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [profile.id, isRunning]);

  const handleOpenUrl = async (targetUrl?: string) => {
    const raw = (targetUrl ?? urlInput).trim();
    if (!raw || !isRunning) return;
    setErrorMsg(null);
    try {
      await invoke<string>('open_profile_url', { id: profile.id, url: raw });
      if (!targetUrl) setUrlInput('');
      setTimeout(() => {
        void loadTabs();
      }, 350);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleActivate = async (targetId: string) => {
    try {
      await invoke('activate_profile_tab', { id: profile.id, targetId });
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleClose = async (targetId: string) => {
    try {
      await invoke('close_profile_tab', { id: profile.id, targetId });
      setTabs((prev) => prev.filter((t) => t.targetId !== targetId));
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  return (
    <div className="bg-card border border-border rounded-xl overflow-hidden">
      <div className="px-5 py-3.5 border-b border-border bg-background/60 flex items-center justify-between gap-3 flex-wrap">
        <div className="flex items-center gap-3">
          <div className="w-8 h-8 rounded-lg bg-secondary border border-border flex items-center justify-center text-foreground shrink-0">
            <AppWindow className="w-4 h-4" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <span className="text-sm font-semibold text-foreground tracking-tight">
                Browser Tabs &amp; Quick URLs
              </span>
              <span className="px-2 py-0.5 rounded text-[10px] font-mono bg-secondary border border-border text-muted-foreground">
                {isRunning ? `${tabs.length} OPEN` : 'OFFLINE'}
              </span>
            </div>
            <p className="text-[11px] text-muted-foreground mt-0.5">
              Open URLs directly inside this profile window and control active tabs over CDP
            </p>
          </div>
        </div>

        <button
          type="button"
          onClick={loadTabs}
          disabled={!isRunning || isLoading}
          className="h-7 px-2.5 rounded-md border border-border bg-secondary hover:bg-accent text-foreground text-[11px] font-medium flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
        >
          <RefreshCw className={cn('w-3.5 h-3.5', isLoading && 'animate-spin')} />
          <span>Refresh Tabs</span>
        </button>
      </div>

      {errorMsg && (
        <div className="px-5 py-2 border-b border-border bg-destructive/10 text-destructive text-xs font-mono flex items-center justify-between gap-2">
          <span className="flex items-center gap-2">
            <AlertCircle className="w-3.5 h-3.5 shrink-0" />
            <span>{errorMsg}</span>
          </span>
          <button
            type="button"
            onClick={() => setErrorMsg(null)}
            className="text-[11px] underline cursor-pointer"
          >
            Dismiss
          </button>
        </div>
      )}

      <div className="p-4 sm:p-5 space-y-3.5">
        {!isRunning ? (
          <div className="border border-border rounded-lg bg-background/50 p-5 flex items-center justify-between gap-3 flex-wrap">
            <span className="text-xs font-mono text-muted-foreground">
              Launch this profile to open URLs and manage live browser tabs.
            </span>
            <button
              type="button"
              onClick={() => onStartProfile(profile.id)}
              className="h-8 px-3.5 rounded-md bg-primary hover:bg-primary/90 text-primary-foreground text-xs font-semibold flex items-center gap-1.5 cursor-pointer"
            >
              <Play className="w-3.5 h-3.5 fill-current" />
              <span>Launch Profile</span>
            </button>
          </div>
        ) : (
          <>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                void handleOpenUrl();
              }}
              className="flex items-center gap-2 flex-wrap"
            >
              <input
                type="text"
                value={urlInput}
                onChange={(e) => setUrlInput(e.target.value)}
                placeholder="Enter URL (e.g. whoer.net or https://example.com)..."
                className="flex-1 min-w-[220px] h-8 px-3 rounded-md bg-background border border-border text-xs font-mono text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-1 focus:ring-ring"
              />
              <button
                type="submit"
                disabled={!urlInput.trim()}
                className="h-8 px-3.5 rounded-md bg-primary hover:bg-primary/90 text-primary-foreground text-xs font-semibold flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
              >
                <Plus className="w-3.5 h-3.5" />
                <span>Open Tab</span>
              </button>
            </form>

            <div className="flex items-center gap-1.5 flex-wrap">
              {QUICK_CHECKS.map((chk) => (
                <button
                  key={chk.url}
                  type="button"
                  onClick={() => void handleOpenUrl(chk.url)}
                  className="h-7 px-2.5 rounded-md border border-border bg-secondary hover:bg-accent text-[11px] font-mono text-muted-foreground hover:text-foreground flex items-center gap-1 cursor-pointer transition-colors"
                >
                  <span>{chk.label}</span>
                  <ExternalLink className="w-3 h-3 opacity-70" />
                </button>
              ))}
            </div>

            {tabs.length > 0 && (
              <div className="border border-border rounded-lg bg-background divide-y divide-border max-h-56 overflow-y-auto">
                {tabs.map((tab) => (
                  <div
                    key={tab.targetId}
                    className="px-3.5 py-2.5 flex items-center justify-between gap-3 hover:bg-secondary/50 transition-colors"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-xs font-medium text-foreground truncate">
                        {tab.title || 'Untitled Tab'}
                      </div>
                      <div className="text-[11px] font-mono text-muted-foreground truncate mt-0.5">
                        {tab.url}
                      </div>
                    </div>

                    <div className="flex items-center gap-1.5 shrink-0">
                      <button
                        type="button"
                        onClick={() => void handleActivate(tab.targetId)}
                        className="h-6 px-2 rounded border border-border bg-secondary hover:bg-accent text-[10.5px] font-mono text-foreground cursor-pointer"
                        title="Focus this tab in browser window"
                      >
                        Focus
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleClose(tab.targetId)}
                        className="h-6 w-6 rounded border border-border bg-secondary hover:bg-destructive/15 text-muted-foreground hover:text-destructive flex items-center justify-center cursor-pointer"
                        title="Close tab"
                      >
                        <X className="w-3 h-3" />
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
};
