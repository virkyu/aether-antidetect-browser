import React, { useMemo, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Search,
  Play,
  Square,
  Edit2,
  Copy,
  Trash2,
  Star,
  Pin,
  Globe,
  Monitor,
  Shield,
  Layers,
  Dices,
  Sparkles,
  Plus,
  ArrowRight,
  LayoutGrid,
  List,
  Cpu,
  Clock,
  Activity,
  CheckCircle2,
  Folder as FolderIcon,
  Check,
  Settings2,
} from 'lucide-react';
import gsap from 'gsap';
import { Button } from '../ui/Button';
import { Badge } from '../ui/Badge';
import { Input } from '../ui/Input';
import { Checkbox } from '../ui/Checkbox';
import { Select } from '../ui/Select';
import {
  Table,
  TableHeader,
  TableBody,
  TableHead,
  TableRow,
  TableCell,
} from '../ui/Table';
import {
  Card,
  CardHeader,
  CardTitle,
  CardDescription,
  CardContent,
} from '../ui/Card';
import { useProfileStore } from '../../stores/profileStore';
import { useProxyStore } from '../../stores/proxyStore';
import { useFolderStore, type Folder } from '../../stores/folderStore';
import { FolderModal } from './FolderModal';
import { cn, formatDuration, formatTimeAgo } from '../../lib/utils';
import { useStaggerEntrance } from '../../lib/animations';
import { randomizeFingerprint } from '../../lib/fingerprintGenerator';
import { useTranslation } from '../../lib/i18n';
import { ProfileDetailView } from './ProfileDetailView';
import type { Profile } from '../../types/profile';

export const ProfileTable: React.FC = () => {
  const { t } = useTranslation();
  const {
    profiles,
    selectedIds,
    searchQuery,
    statusFilter,
    tagFilter,
    sortField,
    sortOrder,
    isLoading,
    selectedProfileId,
    setSelectedProfileId,
    setSearchQuery,
    setStatusFilter,
    setTagFilter,
    setSorting,
    toggleSelectProfile,
    selectAll,
    deselectAll,
    startProfile,
    stopProfile,
    bulkStartProfiles,
    bulkStopProfiles,
    deleteProfile,
    bulkDeleteProfiles,
    moveProfilesToFolder,
    cloneProfile,
    toggleFavorite,
    openCreateModal,
    openEditModal,
    updateProfile,
    seedSampleProfiles,
  } = useProfileStore();

  const { proxies } = useProxyStore();
  const { folders, activeFolderId, setActiveFolderId, getFolderById } = useFolderStore();
  const [viewMode, setViewMode] = useState<'table' | 'grid'>('table');
  const [isFolderModalOpen, setIsFolderModalOpen] = useState(false);
  const [editingFolder, setEditingFolder] = useState<Folder | null>(null);
  const [rowFolderMenuId, setRowFolderMenuId] = useState<string | null>(null);
  const [bulkFolderOpen, setBulkFolderOpen] = useState(false);
  const [bulkUrl, setBulkUrl] = useState('');
  const [isOpeningBulkUrl, setIsOpeningBulkUrl] = useState(false);

  const handleBulkOpenUrl = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!bulkUrl.trim()) return;
    setIsOpeningBulkUrl(true);
    try {
      await invoke<number>('bulk_open_url', { ids: selectedIds, url: bulkUrl.trim() });
      setBulkUrl('');
    } catch (err) {
      console.error('Bulk open URL failed:', err);
    } finally {
      setIsOpeningBulkUrl(false);
    }
  };

  const getFolderColor = (groupId?: string) => {
    if (!groupId) return '#71717a';
    const f = folders.find((folder) => folder.id === groupId);
    return f ? f.color : '#3b82f6';
  };

  const getFolderIcon = (groupId?: string) => {
    if (!groupId) return '📁';
    const f = folders.find((folder) => folder.id === groupId);
    return f?.icon || '📁';
  };

  const getFolderName = (groupId?: string, groupName?: string) => {
    if (!groupId) return '';
    const f = folders.find((folder) => folder.id === groupId);
    return f ? f.name : groupName || 'Folder';
  };

  // Close menus when clicking outside
  useEffect(() => {
    const handleGlobalClick = () => {
      setRowFolderMenuId(null);
      setBulkFolderOpen(false);
    };
    window.addEventListener('click', handleGlobalClick);
    return () => window.removeEventListener('click', handleGlobalClick);
  }, []);

  const proxyMap = useMemo(() => {
    const map = new Map();
    proxies.forEach((p) => map.set(p.id, p));
    return map;
  }, [proxies]);

  const allTags = useMemo(() => {
    const set = new Set<string>();
    profiles.forEach((p) => p.tags.forEach((t) => set.add(t)));
    return Array.from(set);
  }, [profiles]);

  const tableContainerRef = useRef<HTMLDivElement>(null);
  const emptyHeroRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  // Global Ctrl+K / Cmd+K shortcut to focus profile search
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  // Selected single profile view
  const activeDetailProfile = useMemo(() => {
    if (!selectedProfileId) return null;
    return profiles.find((p) => p.id === selectedProfileId) || null;
  }, [selectedProfileId, profiles]);

  // Entrance animations
  useEffect(() => {
    const el = emptyHeroRef.current;
    if (el) {
      gsap.killTweensOf(el);
      gsap.fromTo(
        el,
        { opacity: 0, y: 16, scale: 0.98 },
        { opacity: 1, y: 0, scale: 1, duration: 0.35, ease: 'power3.out', clearProps: 'transform,opacity' }
      );
    }
  }, [profiles.length]);

  // Staggered KPI summary cards & list / bento grid entrance
  useStaggerEntrance(tableContainerRef, '.aether-kpi-card', [profiles.length > 0], { y: 12, stagger: 0.04 });
  useStaggerEntrance(tableContainerRef, '.aether-stagger-item', [viewMode, activeFolderId], { y: 8, stagger: 0.02 });

  // Filtered and sorted profiles
  const filteredProfiles = useMemo(() => {
    return profiles.filter((p) => {
      if (searchQuery) {
        const query = searchQuery.toLowerCase();
        const matchesName = p.name.toLowerCase().includes(query);
        const matchesTags = p.tags.some((t) => t.toLowerCase().includes(query));
        const proxy = p.proxyId ? proxyMap.get(p.proxyId) : null;
        const matchesProxy = proxy
          ? `${proxy.host}:${proxy.port}`.toLowerCase().includes(query) ||
            proxy.title.toLowerCase().includes(query)
          : false;

        if (!matchesName && !matchesTags && !matchesProxy) return false;
      }

      if (statusFilter === 'favorites') {
        if (!p.isFavorite) return false;
      } else if (statusFilter === 'proxied') {
        if (!p.proxyId) return false;
      } else if (statusFilter && p.status !== statusFilter) {
        if (statusFilter === 'idle' && !p.status) {
          // treat undefined status as idle
        } else {
          return false;
        }
      }

      if (tagFilter && !p.tags.includes(tagFilter)) {
        return false;
      }

      if (activeFolderId) {
        if (activeFolderId === 'unassigned') {
          if (p.groupId) return false;
        } else {
          if (p.groupId !== activeFolderId) return false;
        }
      }

      return true;
    }).sort((a, b) => {
      // Pinned always first
      if (a.isPinned && !b.isPinned) return -1;
      if (!a.isPinned && b.isPinned) return 1;

      // Favorites second
      if (a.isFavorite && !b.isFavorite) return -1;
      if (!a.isFavorite && b.isFavorite) return 1;

      let valA: any = (a as any)[sortField];
      let valB: any = (b as any)[sortField];

      if (sortField === 'proxyId') {
        const pA = a.proxyId ? proxyMap.get(a.proxyId) : null;
        const pB = b.proxyId ? proxyMap.get(b.proxyId) : null;
        valA = pA ? `${pA.host}:${pA.port}` : '';
        valB = pB ? `${pB.host}:${pB.port}` : '';
      }

      if (valA === undefined) valA = '';
      if (valB === undefined) valB = '';

      if (valA < valB) return sortOrder === 'asc' ? -1 : 1;
      if (valA > valB) return sortOrder === 'asc' ? 1 : -1;
      return 0;
    });
  }, [profiles, searchQuery, statusFilter, tagFilter, activeFolderId, sortField, sortOrder, proxyMap]);

  const allSelected =
    filteredProfiles.length > 0 &&
    filteredProfiles.every((p) => selectedIds.includes(p.id));

  const handleQuickRandomize = async (profile: Profile, e: React.MouseEvent) => {
    e.stopPropagation();
    const icon = e.currentTarget.querySelector('svg') || e.currentTarget;
    gsap.fromTo(
      icon,
      { rotation: 0 },
      { rotation: 360, duration: 0.45, ease: 'back.out(1.7)', overwrite: true, clearProps: 'transform' }
    );
    const freshFp = randomizeFingerprint(profile.fingerprint);
    await updateProfile({
      id: profile.id,
      fingerprint: freshFp,
    });
  };

  const handleLaunch = async (id: string) => {
    try {
      await startProfile(id);
    } catch (err: any) {
      alert(`Failed to launch profile:\n${err?.message || String(err)}`);
    }
  };

  const handleClone = async (id: string, e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      await cloneProfile(id);
    } catch (err: any) {
      alert(`Failed to duplicate profile:\n${err?.message || String(err)}`);
    }
  };

  // If viewing details of a profile
  if (activeDetailProfile) {
    return <ProfileDetailView profile={activeDetailProfile} />;
  }

  // Empty state
  if (profiles.length === 0 && !isLoading) {
    return (
      <div className="flex-1 flex items-center justify-center p-6 overflow-y-auto bg-background">
        <div ref={emptyHeroRef} className="max-w-xl w-full flex flex-col items-center text-center space-y-6 my-auto">
          <Badge variant="outline" className="gap-2 px-3 py-1 text-xs">
            <Sparkles className="w-3.5 h-3.5 text-amber-400" />
            <span>TypeUI Architecture • 100% Isolated & Private</span>
          </Badge>

          <div className="w-16 h-16 rounded-2xl bg-secondary border border-border flex items-center justify-center text-foreground shadow-xs relative animate-float">
            <Monitor className="w-8 h-8 text-foreground" />
            <div className="absolute -bottom-1 -right-1 w-5 h-5 rounded-full bg-emerald-500/20 border border-emerald-500/40 flex items-center justify-center">
              <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse" />
            </div>
          </div>

          <div className="space-y-2">
            <h2 className="text-xl sm:text-2xl font-bold text-foreground tracking-tight">
              No Browser Profiles Found
            </h2>
            <p className="text-xs sm:text-sm text-muted-foreground max-w-md mx-auto leading-relaxed">
              Launch fully isolated Chromium & Brave browser profiles with independent fingerprints, dedicated cookies, custom proxies, and isolated cache.
            </p>
          </div>

          <div className="flex flex-wrap items-center justify-center gap-3 pt-2">
            <Button
              variant="default"
              size="default"
              onClick={openCreateModal}
              className="gap-2 font-semibold px-4"
            >
              <Plus className="w-4 h-4" />
              <span>Create Profile</span>
            </Button>

            <Button
              variant="secondary"
              size="default"
              onClick={() => seedSampleProfiles()}
              className="gap-2 font-semibold px-4"
            >
              <Sparkles className="w-4 h-4 text-amber-400" />
              <span>Load 3 Demo Profiles</span>
            </Button>
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 w-full text-left pt-3">
            <Card>
              <CardHeader className="p-4 space-y-1">
                <CardTitle className="text-xs flex items-center gap-1.5 font-semibold text-foreground">
                  <Shield className="w-3.5 h-3.5 text-primary" />
                  Deep Fingerprints
                </CardTitle>
                <CardDescription className="text-[11px] leading-relaxed">
                  Canvas noise, audio context, WebRTC leak shield, and WebGL spoofing.
                </CardDescription>
              </CardHeader>
            </Card>

            <Card>
              <CardHeader className="p-4 space-y-1">
                <CardTitle className="text-xs flex items-center gap-1.5 font-semibold text-foreground">
                  <Layers className="w-3.5 h-3.5 text-emerald-400" />
                  Process Isolation
                </CardTitle>
                <CardDescription className="text-[11px] leading-relaxed">
                  Independent user-data-dir, separate cache, and dedicated cookies.
                </CardDescription>
              </CardHeader>
            </Card>

            <Card>
              <CardHeader className="p-4 space-y-1">
                <CardTitle className="text-xs flex items-center gap-1.5 font-semibold text-foreground">
                  <Globe className="w-3.5 h-3.5 text-amber-400" />
                  Proxy Engine
                </CardTitle>
                <CardDescription className="text-[11px] leading-relaxed">
                  Auto-authentication extension for HTTP/SOCKS5 proxies with leak protection.
                </CardDescription>
              </CardHeader>
            </Card>
          </div>
        </div>
      </div>
    );
  }

  const runningCount = profiles.filter((p) => p.status === 'running').length;
  const proxiesCount = profiles.filter((p) => Boolean(p.proxyId)).length;
  const favoriteCount = profiles.filter((p) => p.isFavorite).length;

  return (
    <div ref={tableContainerRef} className="flex flex-col h-full overflow-hidden bg-background min-w-0">
      {/* 4 Metric Cards in dark theme with Satoshi typography and functional filters */}
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3.5 px-5 sm:px-6 py-4 border-b border-[#1a1a1a] bg-[#0a0a0a] shrink-0">
        {/* Card 1: Total Profiles */}
        <div className="aether-kpi-card flex flex-col justify-between rounded-2xl border border-[#1e1e1e] bg-[#0e0e0e] hover:border-[#2a2a2a] hover:-translate-y-0.5 transition-all duration-200 shadow-xs overflow-hidden">
          <div className="p-4 sm:p-5 pb-3">
            <div className="flex items-center justify-between text-zinc-400">
              <span className="text-xs sm:text-[13px] font-medium text-zinc-300">{t.cards.totalProfiles}</span>
            </div>
            <div className="text-2xl sm:text-3xl font-extrabold text-white tracking-tight mt-2.5 font-sans">
              {profiles.length}
            </div>
          </div>
          <div className="px-4 sm:px-5 py-2.5 border-t border-[#1a1a1a] flex items-center justify-end">
            <button
              onClick={() => {
                setSelectedProfileId(null);
                setStatusFilter(null);
              }}
              className={cn(
                "group h-7 px-3 rounded-md border text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.95] cursor-pointer",
                statusFilter === null
                  ? "border-white/20 bg-white/10 text-white font-semibold"
                  : "border-[#2a2a2a] bg-[#141414] hover:bg-[#1c1c1c] text-zinc-300"
              )}
            >
              <span>{statusFilter === null ? t.cards.filterApplied : t.cards.applyFilter}</span>
              <span className="text-zinc-400 transition-transform duration-150 group-hover:translate-x-0.5">→</span>
            </button>
          </div>
        </div>

        {/* Card 2: Active Sessions */}
        <div className="aether-kpi-card flex flex-col justify-between rounded-2xl border border-[#1e1e1e] bg-[#0e0e0e] hover:border-[#2a2a2a] hover:-translate-y-0.5 transition-all duration-200 shadow-xs overflow-hidden">
          <div className="p-4 sm:p-5 pb-3">
            <div className="flex items-center justify-between text-zinc-400">
              <span className="text-xs sm:text-[13px] font-medium text-zinc-300">{t.cards.activeSessions}</span>
            </div>
            <div className="text-2xl sm:text-3xl font-extrabold text-white tracking-tight mt-2.5 font-sans flex items-center gap-2.5">
              <span>{runningCount}</span>
              {runningCount > 0 && (
                <span className="text-[11px] font-semibold text-emerald-400 px-2 py-0.5 rounded-full bg-emerald-500/10 flex items-center gap-1">
                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
                  {t.cards.running}
                </span>
              )}
            </div>
          </div>
          <div className="px-4 sm:px-5 py-2.5 border-t border-[#1a1a1a] flex items-center justify-end">
            <button
              onClick={() => {
                setSelectedProfileId(null);
                setStatusFilter(statusFilter === 'running' ? null : 'running');
              }}
              className={cn(
                "group h-7 px-3 rounded-md border text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.95] cursor-pointer",
                statusFilter === 'running'
                  ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-300 font-semibold"
                  : "border-[#2a2a2a] bg-[#141414] hover:bg-[#1c1c1c] text-zinc-300"
              )}
            >
              <span>{statusFilter === 'running' ? t.cards.filterApplied : t.cards.applyFilter}</span>
              <span className="text-zinc-400 transition-transform duration-150 group-hover:translate-x-0.5">→</span>
            </button>
          </div>
        </div>

        {/* Card 3: Proxied Profiles */}
        <div className="aether-kpi-card flex flex-col justify-between rounded-2xl border border-[#1e1e1e] bg-[#0e0e0e] hover:border-[#2a2a2a] hover:-translate-y-0.5 transition-all duration-200 shadow-xs overflow-hidden">
          <div className="p-4 sm:p-5 pb-3">
            <div className="flex items-center justify-between text-zinc-400">
              <span className="text-xs sm:text-[13px] font-medium text-zinc-300">{t.cards.proxiedProfiles}</span>
            </div>
            <div className="text-2xl sm:text-3xl font-extrabold text-white tracking-tight mt-2.5 font-sans">
              {proxiesCount}
            </div>
          </div>
          <div className="px-4 sm:px-5 py-2.5 border-t border-[#1a1a1a] flex items-center justify-end">
            <button
              onClick={() => {
                setSelectedProfileId(null);
                setStatusFilter(statusFilter === 'proxied' ? null : 'proxied');
              }}
              className={cn(
                "group h-7 px-3 rounded-md border text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.95] cursor-pointer",
                statusFilter === 'proxied'
                  ? "border-white/20 bg-white/10 text-white font-semibold"
                  : "border-[#2a2a2a] bg-[#141414] hover:bg-[#1c1c1c] text-zinc-300"
              )}
            >
              <span>{statusFilter === 'proxied' ? t.cards.filterApplied : t.cards.applyFilter}</span>
              <span className="text-zinc-400 transition-transform duration-150 group-hover:translate-x-0.5">→</span>
            </button>
          </div>
        </div>

        {/* Card 4: Favorite Profiles */}
        <div className="aether-kpi-card flex flex-col justify-between rounded-2xl border border-[#1e1e1e] bg-[#0e0e0e] hover:border-[#2a2a2a] hover:-translate-y-0.5 transition-all duration-200 shadow-xs overflow-hidden">
          <div className="p-4 sm:p-5 pb-3">
            <div className="flex items-center justify-between text-zinc-400">
              <span className="text-xs sm:text-[13px] font-medium text-zinc-300">{t.cards.favoriteProfiles}</span>
            </div>
            <div className="text-2xl sm:text-3xl font-extrabold text-white tracking-tight mt-2.5 font-sans flex items-center gap-2">
              <span>{favoriteCount}</span>
              {favoriteCount > 0 && (
                <Star className="w-4 h-4 fill-amber-400 text-amber-400 inline" />
              )}
            </div>
          </div>
          <div className="px-4 sm:px-5 py-2.5 border-t border-[#1a1a1a] flex items-center justify-end">
            <button
              onClick={() => {
                setSelectedProfileId(null);
                setStatusFilter(statusFilter === 'favorites' ? null : 'favorites');
              }}
              className={cn(
                "group h-7 px-3 rounded-md border text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.95] cursor-pointer",
                statusFilter === 'favorites'
                  ? "border-amber-500/30 bg-amber-500/10 text-amber-300 font-semibold"
                  : "border-[#2a2a2a] bg-[#141414] hover:bg-[#1c1c1c] text-zinc-300"
              )}
            >
              <span>{statusFilter === 'favorites' ? t.cards.filterApplied : t.cards.applyFilter}</span>
              <span className="text-zinc-400 transition-transform duration-150 group-hover:translate-x-0.5">→</span>
            </button>
          </div>
        </div>
      </div>

      {/* Folder Navigation Strip */}
      <div className="px-5 sm:px-6 py-2 border-b border-[#1a1a1a] bg-[#0c0c0c] flex items-center justify-between gap-2 overflow-x-auto shrink-0 select-none">
        <div className="flex items-center gap-1.5 flex-nowrap min-w-0">
          <button
            onClick={() => setActiveFolderId(null)}
            className={cn(
              "h-7 px-3 rounded-md text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.95] hover:-translate-y-0.5 cursor-pointer shrink-0 border",
              activeFolderId === null
                ? "bg-primary text-primary-foreground border-primary font-semibold shadow-xs"
                : "bg-[#141414] border-[#222222] text-zinc-400 hover:bg-[#1a1a1a] hover:text-white"
            )}
          >
            <FolderIcon className="w-3.5 h-3.5" />
            <span>{t.folders.all}</span>
            <span
              className={cn(
                "text-[10px] px-1.5 py-0.2 rounded-full font-mono",
                activeFolderId === null ? "bg-black/25 text-primary-foreground" : "bg-[#222222] text-zinc-400"
              )}
            >
              {profiles.length}
            </span>
          </button>

          {folders.map((f) => {
            const count = profiles.filter((p) => p.groupId === f.id).length;
            const isActive = activeFolderId === f.id;
            const folderIcon = f.icon || '📁';
            return (
              <div key={f.id} className="relative group shrink-0 flex items-center">
                <button
                  onClick={() => setActiveFolderId(f.id)}
                  style={
                    isActive
                      ? {
                          borderColor: `${f.color}80`,
                          backgroundColor: `${f.color}18`,
                          color: f.color,
                          boxShadow: `0 0 14px ${f.color}30`,
                        }
                      : undefined
                  }
                  className={cn(
                    "h-7 pl-2.5 pr-1.5 rounded-md text-xs font-medium flex items-center gap-1.5 transition-all duration-150 active:scale-[0.96] hover:-translate-y-0.5 cursor-pointer border",
                    isActive
                      ? "font-semibold ring-1"
                      : "bg-[#141414] border-[#222222] text-zinc-300 hover:bg-[#1a1a1a] hover:text-white hover:border-[#333333]"
                  )}
                >
                  <span className="text-xs shrink-0">{folderIcon}</span>
                  <span
                    className="w-2 h-2 rounded-full shrink-0 shadow-xs"
                    style={{ backgroundColor: f.color }}
                  />
                  <span className="truncate max-w-[130px]">{f.name}</span>
                  <span
                    className={cn(
                      "text-[10px] px-1.5 py-0.2 rounded-full font-mono",
                      isActive ? "bg-black/40 text-inherit font-bold" : "bg-[#222222] text-zinc-400"
                    )}
                  >
                    {count}
                  </span>
                  <span
                    onClick={(e) => {
                      e.stopPropagation();
                      setEditingFolder(f);
                      setIsFolderModalOpen(true);
                    }}
                    className="w-4 h-4 rounded hover:bg-white/10 flex items-center justify-center opacity-60 hover:opacity-100 transition-opacity ml-0.5 text-zinc-400 hover:text-white"
                    title={t.folders.editFolder}
                  >
                    <Settings2 className="w-3 h-3" />
                  </span>
                </button>
              </div>
            );
          })}

          {profiles.some((p) => !p.groupId) && (
            <button
              onClick={() => setActiveFolderId('unassigned')}
              className={cn(
                "h-7 px-2.5 rounded-md text-xs font-medium flex items-center gap-1.5 transition-all cursor-pointer shrink-0 border",
                activeFolderId === 'unassigned'
                  ? "border-primary bg-muted/80 text-foreground ring-1 ring-primary font-semibold shadow-xs"
                  : "bg-[#141414] border-[#222222] text-zinc-400 hover:bg-[#1a1a1a] hover:text-white"
              )}
            >
              <FolderIcon className="w-3.5 h-3.5 text-zinc-500" />
              <span>{t.folders.unassigned}</span>
              <span className="text-[10px] px-1.5 py-0.2 rounded-full font-mono bg-[#222222] text-zinc-400">
                {profiles.filter((p) => !p.groupId).length}
              </span>
            </button>
          )}

          <button
            onClick={() => {
              setEditingFolder(null);
              setIsFolderModalOpen(true);
            }}
            className="h-7 px-2.5 rounded-md text-xs font-medium border border-dashed border-[#2a2a2a] text-zinc-400 hover:text-white hover:border-primary/50 hover:bg-[#161616] flex items-center gap-1 transition-colors cursor-pointer shrink-0"
            title={t.folders.newFolder}
          >
            <Plus className="w-3.5 h-3.5 text-primary" />
            <span>{t.folders.newFolder}</span>
          </button>
        </div>
      </div>

      {/* Filter and Search Bar */}
      <div className="px-5 sm:px-6 py-2.5 border-b border-border bg-card/60 flex items-center justify-between gap-3 shrink-0 flex-wrap">
        <div className="flex items-center gap-3 flex-wrap flex-1 min-w-0">
          <Input
            ref={searchInputRef}
            icon={<Search className="w-3.5 h-3.5 text-muted-foreground" />}
            placeholder={t.profiles.searchPlaceholder}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape' && searchQuery) {
                setSearchQuery('');
                e.currentTarget.blur();
              }
            }}
            className="w-52 sm:w-64 h-8 text-xs"
          />

          {/* Status Filter Buttons */}
          <div className="flex items-center gap-1 bg-muted p-0.5 rounded-md border border-border text-xs shrink-0">
            {[
              { id: 'all', label: t.profiles.filterAll },
              { id: 'running', label: t.profiles.filterRunning },
              { id: 'idle', label: t.profiles.filterIdle },
              { id: 'error', label: t.profiles.filterError },
            ].map(({ id: st, label }) => {
              const isSelected = (statusFilter === null && st === 'all') || statusFilter === st;
              return (
                <Button
                  key={st}
                  variant={isSelected ? 'secondary' : 'ghost'}
                  size="sm"
                  onClick={() => setStatusFilter(st === 'all' ? null : st)}
                  className={cn(
                    'h-7 px-2.5 text-xs capitalize font-medium',
                    isSelected && 'bg-background text-foreground shadow-xs'
                  )}
                >
                  {label}
                </Button>
              );
            })}
          </div>

          {/* Tag Filter */}
          {allTags.length > 0 && (
            <div className="w-36 shrink-0">
              <Select
                value={tagFilter || 'all'}
                onChange={(val) => setTagFilter(val === 'all' ? null : val)}
                options={[
                  { value: 'all', label: 'All Tags' },
                  ...allTags.map((t) => ({ value: t, label: `#${t}` })),
                ]}
                triggerClassName="h-8 text-xs"
              />
            </div>
          )}
        </div>

        {/* View Mode Switcher and Counts */}
        <div className="flex items-center gap-3 shrink-0">
          <div className="flex items-center bg-muted p-0.5 rounded-md border border-border">
            <Button
              variant={viewMode === 'table' ? 'secondary' : 'ghost'}
              size="icon"
              onClick={() => setViewMode('table')}
              className={cn('h-7 w-7', viewMode === 'table' && 'bg-background shadow-xs text-foreground')}
              title="Table View"
            >
              <List className="w-3.5 h-3.5" />
            </Button>
            <Button
              variant={viewMode === 'grid' ? 'secondary' : 'ghost'}
              size="icon"
              onClick={() => setViewMode('grid')}
              className={cn('h-7 w-7', viewMode === 'grid' && 'bg-background shadow-xs text-foreground')}
              title="Bento Grid View"
            >
              <LayoutGrid className="w-3.5 h-3.5" />
            </Button>
          </div>

          <div className="text-xs text-muted-foreground font-mono">
            <strong className="text-foreground">{filteredProfiles.length}</strong> / {profiles.length}
          </div>
        </div>
      </div>

      {/* Bulk Action Banner */}
      {selectedIds.length > 0 && (
        <div className="px-5 sm:px-6 py-2 bg-muted/70 border-b border-border flex items-center justify-between shrink-0 flex-wrap gap-2 animate-in fade-in-0 slide-in-from-top-2">
          <div className="flex items-center gap-3">
            <span className="text-xs font-semibold text-foreground">
              {selectedIds.length} {selectedIds.length === 1 ? 'profile' : 'profiles'} selected
            </span>
            <Button
              variant="outline"
              size="sm"
              onClick={deselectAll}
              className="h-7 text-xs px-2.5"
            >
              Deselect All
            </Button>
          </div>

          <div className="flex items-center gap-2 flex-wrap">
            <Button
              variant="secondary"
              size="sm"
              onClick={() => bulkStartProfiles(selectedIds)}
              className="h-7 text-xs text-emerald-400 hover:bg-emerald-500/10 px-3 gap-1.5"
            >
              <Play className="w-3.5 h-3.5 fill-current" />
              Start Selected
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => bulkStopProfiles(selectedIds)}
              className="h-7 text-xs px-3 gap-1.5"
            >
              <Square className="w-3.5 h-3.5" />
              Stop Selected
            </Button>

            {/* Bulk Open URL in Selected Running Windows */}
            <form onSubmit={handleBulkOpenUrl} className="flex items-center gap-1.5">
              <Input
                type="text"
                value={bulkUrl}
                onChange={(e) => setBulkUrl(e.target.value)}
                placeholder="Open URL in running..."
                className="h-7 w-44 text-xs font-mono"
              />
              <Button
                type="submit"
                variant="outline"
                size="sm"
                loading={isOpeningBulkUrl}
                disabled={!bulkUrl.trim()}
                className="h-7 text-xs px-2.5 gap-1"
                title="Open URL across all selected running profiles"
              >
                <Globe className="w-3 h-3" />
                <span>Open</span>
              </Button>
            </form>

            {/* Bulk Move to Folder */}
            <div className="relative" onClick={(e) => e.stopPropagation()}>
              <Button
                variant="outline"
                size="sm"
                onClick={() => setBulkFolderOpen(!bulkFolderOpen)}
                className="h-7 text-xs px-2.5 gap-1.5 font-medium"
              >
                <FolderIcon className="w-3.5 h-3.5 text-primary" />
                <span>{t.folders.moveToFolder}</span>
              </Button>
              {bulkFolderOpen && (
                <div className="absolute right-0 top-8 z-50 w-52 rounded-lg border border-border bg-popover p-1.5 shadow-2xl space-y-0.5 animate-in fade-in-0 zoom-in-95">
                  <div className="text-[10px] font-semibold text-muted-foreground uppercase px-2 py-1">
                    {t.folders.assignFolder}
                  </div>
                  {folders.map((f) => (
                    <button
                      key={f.id}
                      onClick={() => {
                        moveProfilesToFolder(selectedIds, f.id, f.name);
                        setBulkFolderOpen(false);
                      }}
                      className="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-xs hover:bg-muted text-foreground text-left cursor-pointer"
                    >
                      <span className="text-xs">{f.icon || '📁'}</span>
                      <span className="w-2 h-2 rounded-full shrink-0" style={{ backgroundColor: f.color }} />
                      <span className="truncate flex-1">{f.name}</span>
                    </button>
                  ))}
                  <div className="h-px bg-border my-1" />
                  <button
                    onClick={() => {
                      moveProfilesToFolder(selectedIds, null, undefined);
                      setBulkFolderOpen(false);
                    }}
                    className="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-xs hover:bg-destructive/15 text-muted-foreground hover:text-destructive text-left cursor-pointer"
                  >
                    <span>✕</span>
                    <span className="truncate">{t.folders.removeFromFolder}</span>
                  </button>
                </div>
              )}
            </div>

            <Button
              variant="destructive"
              size="sm"
              onClick={() => bulkDeleteProfiles(selectedIds)}
              className="h-7 text-xs px-2.5 gap-1.5"
            >
              <Trash2 className="w-3.5 h-3.5" />
              Delete Selected
            </Button>
          </div>
        </div>
      )}

      {/* Content Rendering: Bento Grid or Standard Table */}
      {viewMode === 'grid' ? (
        <div className="flex-1 overflow-y-auto p-5 sm:p-6">
          {filteredProfiles.length === 0 ? (
            <div className="py-20 text-center text-muted-foreground flex flex-col items-center justify-center gap-2">
              <Search className="w-8 h-8 text-muted-foreground/60" />
              <p className="text-sm font-semibold text-foreground">No profiles match criteria</p>
            </div>
          ) : (
            <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-4">
              {filteredProfiles.map((profile) => {
                const isSelected = selectedIds.includes(profile.id);
                const isRunning = profile.status === 'running';
                const proxy = profile.proxyId ? proxyMap.get(profile.proxyId) : null;

                return (
                  <Card
                    key={profile.id}
                    onClick={() => setSelectedProfileId(profile.id)}
                    className={cn(
                      'aether-stagger-item group relative transition-all duration-200 cursor-pointer flex flex-col justify-between overflow-hidden',
                      'hover:border-primary/40 hover:shadow-md hover:-translate-y-0.5',
                      isSelected && 'border-primary ring-1 ring-primary'
                    )}
                  >
                    <div className="p-4 space-y-3">
                      {/* Top Header */}
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          <div onClick={(e) => e.stopPropagation()}>
                            <Checkbox
                              checked={isSelected}
                              onCheckedChange={() => toggleSelectProfile(profile.id)}
                            />
                          </div>
                          <div className="flex flex-col min-w-0">
                            <span className="font-bold text-sm text-foreground truncate group-hover:text-primary transition-colors">
                              {profile.name}
                            </span>
                            <span className="text-[10px] text-muted-foreground font-mono">
                              {profile.fingerprint.browserType} • {profile.fingerprint.osType}
                            </span>
                            {profile.groupId && (
                              <span
                                className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md text-[10px] font-semibold border max-w-fit mt-1 shadow-xs transition-all"
                                style={{
                                  backgroundColor: `${getFolderColor(profile.groupId)}18`,
                                  borderColor: `${getFolderColor(profile.groupId)}50`,
                                  color: getFolderColor(profile.groupId),
                                  boxShadow: `0 0 10px ${getFolderColor(profile.groupId)}20`,
                                }}
                              >
                                <span className="text-xs">{getFolderIcon(profile.groupId)}</span>
                                <span className="truncate max-w-[120px]">{getFolderName(profile.groupId, profile.groupName)}</span>
                              </span>
                            )}
                          </div>
                        </div>

                        <div className="flex items-center gap-1 shrink-0" onClick={(e) => e.stopPropagation()}>
                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => toggleFavorite(profile.id)}
                            className={cn(
                              'h-6 w-6 p-0 hover:bg-transparent',
                              profile.isFavorite
                                ? 'text-amber-400'
                                : 'text-muted-foreground/40 hover:text-muted-foreground'
                            )}
                          >
                            <Star className="w-3.5 h-3.5 fill-current" />
                          </Button>
                        </div>
                      </div>

                      {/* Status and Specs Bento Strip */}
                      <div className="grid grid-cols-2 gap-2 pt-1 text-xs">
                        <div className="p-2 rounded-md bg-muted/50 border border-border flex flex-col">
                          <span className="text-[10px] text-muted-foreground uppercase font-medium">Status</span>
                          {isRunning ? (
                            <span className="text-emerald-400 font-semibold font-mono text-xs flex items-center gap-1 mt-0.5">
                              <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
                              Running
                            </span>
                          ) : (
                            <span className="text-muted-foreground text-xs mt-0.5">Idle</span>
                          )}
                        </div>

                        <div className="p-2 rounded-md bg-muted/50 border border-border flex flex-col">
                          <span className="text-[10px] text-muted-foreground uppercase font-medium">Screen</span>
                          <span className="font-mono text-xs text-foreground mt-0.5">
                            {profile.fingerprint.screenWidth}×{profile.fingerprint.screenHeight}
                          </span>
                        </div>
                      </div>

                      {/* Proxy Pill */}
                      <div className="p-2 rounded-md bg-muted/30 border border-border text-[11px] font-mono flex items-center justify-between">
                        <div className="flex items-center gap-1.5 text-foreground truncate">
                          <Globe className="w-3 h-3 text-muted-foreground shrink-0" />
                          <span className="truncate">
                            {proxy ? `${proxy.host}:${proxy.port}` : 'Direct Network'}
                          </span>
                        </div>
                        {proxy?.latencyMs && (
                          <span className="text-emerald-400 font-bold shrink-0">{proxy.latencyMs}ms</span>
                        )}
                      </div>

                      {/* Tags */}
                      {profile.tags.length > 0 && (
                        <div className="flex flex-wrap gap-1">
                          {profile.tags.map((tag) => (
                            <Badge key={tag} variant="secondary" className="text-[10px] py-0 px-1.5 font-normal">
                              #{tag}
                            </Badge>
                          ))}
                        </div>
                      )}
                    </div>

                    {/* Bottom Action Footer */}
                    <div className="p-3 bg-muted/40 border-t border-border flex items-center justify-between gap-2" onClick={(e) => e.stopPropagation()}>
                      <div className="flex items-center gap-1">
                        <Button
                          variant="ghost"
                          size="icon"
                          onClick={(e) => handleQuickRandomize(profile, e)}
                          className="h-7 w-7 text-muted-foreground hover:text-foreground"
                          title="Randomize Fingerprint"
                        >
                          <Dices className="w-3.5 h-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          onClick={() => openEditModal(profile)}
                          className="h-7 w-7 text-muted-foreground hover:text-foreground"
                          title={t.profiles.actionEdit}
                        >
                          <Edit2 className="w-3.5 h-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          onClick={(e) => handleClone(profile.id, e)}
                          className="h-7 w-7 text-muted-foreground hover:text-foreground"
                          title={t.profiles.actionClone}
                        >
                          <Copy className="w-3.5 h-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          onClick={() => deleteProfile(profile.id)}
                          className="h-7 w-7 text-muted-foreground hover:text-destructive hover:bg-destructive/10"
                          title={t.profiles.actionDelete}
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </Button>
                      </div>

                      {isRunning ? (
                        <Button
                          variant="destructive"
                          size="sm"
                          onClick={() => stopProfile(profile.id)}
                          className="h-7 px-3 text-xs gap-1.5 font-medium"
                        >
                          <Square className="w-3 h-3 fill-current" />
                          Stop
                        </Button>
                      ) : (
                        <Button
                          variant="default"
                          size="sm"
                          onClick={() => handleLaunch(profile.id)}
                          className="h-7 px-3 text-xs gap-1.5 font-semibold"
                        >
                          <Play className="w-3 h-3 fill-current" />
                          Launch
                        </Button>
                      )}
                    </div>
                  </Card>
                );
              })}
            </div>
          )}
        </div>
      ) : (
        /* Table View */
        <div className="flex-1 overflow-auto">
          <Table className="min-w-[840px]">
            <TableHeader>
              <TableRow>
                <TableHead className="w-10 px-4">
                  <Checkbox
                    checked={allSelected}
                    onCheckedChange={(checked) => (checked ? selectAll() : deselectAll())}
                  />
                </TableHead>
                <TableHead className="w-8 px-1 text-center">★</TableHead>
                <TableHead className="min-w-[190px]">Profile Name</TableHead>
                <TableHead className="w-28">{t.profiles.colFolder}</TableHead>
                <TableHead className="w-28">Status</TableHead>
                <TableHead className="w-36">Tags</TableHead>
                <TableHead className="w-44">Proxy</TableHead>
                <TableHead className="w-36">Fingerprint</TableHead>
                <TableHead className="w-28">Last Active</TableHead>
                <TableHead className="w-40 text-right">Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filteredProfiles.length === 0 ? (
                <TableRow>
                  <TableCell colSpan={10} className="py-20 text-center text-muted-foreground">
                    <div className="flex flex-col items-center justify-center gap-2 max-w-sm mx-auto">
                      <Search className="w-8 h-8 text-muted-foreground/60" />
                      <p className="text-sm font-semibold text-foreground">No profiles found</p>
                      <p className="text-xs text-muted-foreground">
                        Try adjusting your search query or filter parameters.
                      </p>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          setSearchQuery('');
                          setStatusFilter(null);
                          setTagFilter(null);
                        }}
                        className="mt-2 text-xs"
                      >
                        Reset Filters
                      </Button>
                    </div>
                  </TableCell>
                </TableRow>
              ) : (
                filteredProfiles.map((profile) => {
                  const isSelected = selectedIds.includes(profile.id);
                  const isRunning = profile.status === 'running';
                  const proxy = profile.proxyId ? proxyMap.get(profile.proxyId) : null;

                  return (
                    <TableRow
                      key={profile.id}
                      onClick={() => setSelectedProfileId(profile.id)}
                      className="aether-stagger-item cursor-pointer group transition-colors duration-150"
                      data-state={isSelected ? 'selected' : undefined}
                    >
                      {/* Checkbox */}
                      <TableCell className="px-4" onClick={(e) => e.stopPropagation()}>
                        <Checkbox
                          checked={isSelected}
                          onCheckedChange={() => toggleSelectProfile(profile.id)}
                        />
                      </TableCell>

                      {/* Star / Favorite */}
                      <TableCell className="px-1 text-center" onClick={(e) => e.stopPropagation()}>
                        <Button
                          variant="ghost"
                          size="icon"
                          onClick={() => toggleFavorite(profile.id)}
                          className={cn(
                            'h-6 w-6 p-0 hover:bg-transparent',
                            profile.isFavorite
                              ? 'text-amber-400 hover:text-amber-300'
                              : 'text-muted-foreground/40 hover:text-muted-foreground opacity-0 group-hover:opacity-100'
                          )}
                        >
                          <Star className="w-3.5 h-3.5 fill-current" />
                        </Button>
                      </TableCell>

                      {/* Name + Engine info */}
                      <TableCell>
                        <div className="flex items-center gap-2">
                          <div className="flex flex-col truncate max-w-[240px]">
                            <div className="flex items-center gap-1.5 truncate">
                              <span className="font-semibold text-sm text-foreground hover:text-primary transition-colors truncate">
                                {profile.name}
                              </span>
                              {profile.isPinned && (
                                <Pin className="w-3 h-3 text-muted-foreground fill-current shrink-0" />
                              )}
                            </div>
                            <div className="flex items-center gap-1 mt-0.5 text-xs text-muted-foreground font-mono truncate">
                              <span className="capitalize">{profile.fingerprint.osType}</span>
                              <span>•</span>
                              <span className="capitalize text-foreground font-medium">{profile.fingerprint.browserType}</span>
                              {profile.debuggingPort && (
                                <>
                                  <span>•</span>
                                  <span className="text-muted-foreground">:{profile.debuggingPort}</span>
                                </>
                              )}
                            </div>
                          </div>
                        </div>
                      </TableCell>

                      {/* Folder Cell */}
                      <TableCell onClick={(e) => e.stopPropagation()}>
                        <div className="relative inline-block text-left">
                          {profile.groupId ? (
                            <button
                              onClick={() => setRowFolderMenuId(rowFolderMenuId === profile.id ? null : profile.id)}
                              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[11px] font-semibold border hover:brightness-125 transition-all cursor-pointer shadow-xs"
                              style={{
                                backgroundColor: `${getFolderColor(profile.groupId)}18`,
                                borderColor: `${getFolderColor(profile.groupId)}50`,
                                color: getFolderColor(profile.groupId),
                                boxShadow: `0 0 10px ${getFolderColor(profile.groupId)}18`,
                              }}
                              title={t.folders.assignFolder}
                            >
                              <span className="text-xs">{getFolderIcon(profile.groupId)}</span>
                              <span className="truncate max-w-[95px]">{getFolderName(profile.groupId, profile.groupName)}</span>
                            </button>
                          ) : (
                            <button
                              onClick={() => setRowFolderMenuId(rowFolderMenuId === profile.id ? null : profile.id)}
                              className="inline-flex items-center gap-1.5 text-[11px] text-zinc-400 hover:text-white hover:bg-zinc-800/60 px-2 py-0.5 rounded border border-dashed border-zinc-700/80 transition-colors cursor-pointer opacity-70 group-hover:opacity-100"
                              title={t.folders.assignFolder}
                            >
                              <Plus className="w-3 h-3 text-zinc-400" />
                              <span>{t.folders.folderLabel}</span>
                            </button>
                          )}

                          {rowFolderMenuId === profile.id && (
                            <div className="absolute left-0 top-8 z-50 w-52 rounded-lg border border-border bg-popover p-1.5 shadow-2xl space-y-0.5 animate-in fade-in-0 zoom-in-95">
                              <div className="text-[10px] font-semibold text-muted-foreground uppercase px-2 py-1">
                                {t.folders.moveToFolder}
                              </div>
                              {folders.map((f) => (
                                <button
                                  key={f.id}
                                  onClick={() => {
                                    moveProfilesToFolder([profile.id], f.id, f.name);
                                    setRowFolderMenuId(null);
                                  }}
                                  className="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-xs hover:bg-muted text-foreground text-left cursor-pointer"
                                >
                                  <span className="text-xs">{f.icon || '📁'}</span>
                                  <span className="w-2 h-2 rounded-full shrink-0" style={{ backgroundColor: f.color }} />
                                  <span className="truncate flex-1 font-medium">{f.name}</span>
                                  {profile.groupId === f.id && <Check className="w-3.5 h-3.5 text-primary ml-auto" />}
                                </button>
                              ))}
                              <div className="h-px bg-border my-1" />
                              <button
                                onClick={() => {
                                  setRowFolderMenuId(null);
                                  setEditingFolder(null);
                                  setIsFolderModalOpen(true);
                                }}
                                className="w-full flex items-center gap-2 px-2 py-1 rounded text-xs hover:bg-muted text-primary text-left cursor-pointer font-medium"
                              >
                                <Plus className="w-3.5 h-3.5" />
                                <span>{t.folders.newFolder}</span>
                              </button>
                              {profile.groupId && (
                                <button
                                  onClick={() => {
                                    moveProfilesToFolder([profile.id], null, undefined);
                                    setRowFolderMenuId(null);
                                  }}
                                  className="w-full flex items-center gap-2 px-2 py-1.5 rounded text-xs hover:bg-destructive/15 text-destructive text-left cursor-pointer"
                                >
                                  <span>✕</span>
                                  <span>{t.folders.removeFromFolder}</span>
                                </button>
                              )}
                            </div>
                          )}
                        </div>
                      </TableCell>

                      {/* Status */}
                      <TableCell>
                        {isRunning ? (
                          <div className="flex items-center gap-1.5">
                            <span className="relative flex h-2 w-2">
                              <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-emerald-400 opacity-75" />
                              <span className="relative inline-flex rounded-full h-2 w-2 bg-emerald-400" />
                            </span>
                            <span className="text-emerald-400 font-semibold text-xs">Running</span>
                            {profile.totalRuntimeSec > 0 && (
                              <span className="text-xs font-mono text-muted-foreground">
                                ({formatDuration(profile.totalRuntimeSec)})
                              </span>
                            )}
                          </div>
                        ) : profile.status === 'stopping' ? (
                          <div className="flex items-center gap-1.5">
                            <span className="w-2.5 h-2.5 rounded-full border-2 border-amber-400 border-t-transparent animate-spin" />
                            <span className="text-amber-400 text-xs">Stopping...</span>
                          </div>
                        ) : profile.status === 'error' ? (
                          <div className="flex items-center gap-1.5">
                            <span className="w-2 h-2 rounded-full bg-destructive" />
                            <span className="text-destructive text-xs">Failed</span>
                          </div>
                        ) : (
                          <div className="flex items-center gap-1.5 text-muted-foreground">
                            <span className="w-2 h-2 rounded-full bg-muted-foreground/50" />
                            <span className="text-xs">Idle</span>
                          </div>
                        )}
                      </TableCell>

                      {/* Tags */}
                      <TableCell>
                        <div className="flex flex-wrap gap-1.5 items-center max-w-[160px]">
                          {profile.tags.length > 0 ? (
                            profile.tags.map((tag) => (
                              <Badge key={tag} variant="secondary" className="text-xs py-0.5 px-2">
                                #{tag}
                              </Badge>
                            ))
                          ) : (
                            <span className="text-muted-foreground/60 text-xs">—</span>
                          )}
                        </div>
                      </TableCell>

                      {/* Proxy */}
                      <TableCell>
                        {proxy ? (
                          <div className="flex flex-col font-mono text-xs truncate max-w-[180px]">
                            <div className="flex items-center gap-1.5 text-foreground truncate">
                              <span
                                className={`w-2 h-2 rounded-full shrink-0 ${
                                  proxy.status === 'active'
                                    ? 'bg-emerald-400'
                                    : proxy.status === 'failed'
                                    ? 'bg-destructive'
                                    : 'bg-muted-foreground'
                                }`}
                              />
                              <span className="truncate font-medium">{proxy.host}:{proxy.port}</span>
                            </div>
                            <div className="flex items-center gap-1 text-[11px] text-muted-foreground uppercase mt-0.5">
                              <span>{proxy.protocol}</span>
                              {proxy.latencyMs && (
                                <span className="text-emerald-400 font-semibold">{proxy.latencyMs}ms</span>
                              )}
                              {proxy.countryCode && (
                                <span>[{proxy.countryCode}]</span>
                              )}
                            </div>
                          </div>
                        ) : (
                          <span className="text-muted-foreground text-xs flex items-center gap-1.5 font-medium">
                            <Globe className="w-3.5 h-3.5 text-muted-foreground/70" />
                            Direct Network
                          </span>
                        )}
                      </TableCell>

                      {/* Fingerprint summary */}
                      <TableCell className="text-xs text-muted-foreground font-mono">
                        <div className="text-foreground font-medium">{profile.fingerprint.screenWidth}×{profile.fingerprint.screenHeight}</div>
                        <div className="text-[11px] text-muted-foreground mt-0.5 truncate max-w-[130px]">
                          {profile.fingerprint.timezone.replace('America/', '').replace('Europe/', '')}
                        </div>
                      </TableCell>

                      {/* Last active */}
                      <TableCell className="text-muted-foreground text-xs">
                        {formatTimeAgo(profile.lastLaunchedAt)}
                      </TableCell>

                      {/* Actions */}
                      <TableCell className="text-right" onClick={(e) => e.stopPropagation()}>
                        <div className="flex items-center justify-end gap-1.5">
                          {isRunning ? (
                            <Button
                              variant="secondary"
                              size="sm"
                              className="h-7 px-2.5 text-amber-400 hover:bg-amber-500/10 text-xs font-semibold gap-1"
                              onClick={() => stopProfile(profile.id)}
                              title="Stop Profile"
                            >
                              <Square className="w-3 h-3 fill-current" />
                              Stop
                            </Button>
                          ) : (
                            <Button
                              variant="secondary"
                              size="sm"
                              className="h-7 px-2.5 text-emerald-400 hover:bg-emerald-500/10 font-semibold text-xs gap-1"
                              onClick={() => handleLaunch(profile.id)}
                              title="Start Profile"
                            >
                              <Play className="w-3 h-3 fill-current" />
                              Start
                            </Button>
                          )}

                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={(e) => handleQuickRandomize(profile, e)}
                            className="h-7 w-7 text-muted-foreground hover:text-foreground"
                            title="Quick Randomize Resolution & Timezone"
                          >
                            <Dices className="w-3.5 h-3.5" />
                          </Button>

                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => openEditModal(profile)}
                            className="h-7 w-7 text-muted-foreground hover:text-foreground"
                            title={t.profiles.actionEdit}
                          >
                            <Edit2 className="w-3.5 h-3.5" />
                          </Button>

                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={(e) => handleClone(profile.id, e)}
                            className="h-7 w-7 text-muted-foreground hover:text-foreground"
                            title={t.profiles.actionClone}
                          >
                            <Copy className="w-3.5 h-3.5" />
                          </Button>

                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => deleteProfile(profile.id)}
                            className="h-7 w-7 text-muted-foreground hover:text-destructive hover:bg-destructive/10"
                            title={t.profiles.actionDelete}
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </Button>

                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => setSelectedProfileId(profile.id)}
                            className="h-7 w-7 text-muted-foreground hover:text-foreground"
                            title="View Profile Details"
                          >
                            <ArrowRight className="w-3.5 h-3.5" />
                          </Button>
                        </div>
                      </TableCell>
                    </TableRow>
                  );
                })
              )}
            </TableBody>
          </Table>
        </div>
      )}

      {/* Folder Creation & Edit Modal */}
      <FolderModal
        isOpen={isFolderModalOpen}
        onClose={() => {
          setIsFolderModalOpen(false);
          setEditingFolder(null);
        }}
        folderToEdit={editingFolder}
      />
    </div>
  );
};
