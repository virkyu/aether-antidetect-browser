import React, { useState, useRef, useEffect } from 'react';
import {
  Users,
  User,
  ShieldCheck,
  Zap,
  Layers,
  Puzzle,
  History,
  Settings,
  ChevronLeft,
  ChevronRight,
  PlusSquare,
  PlusCircle,
  Plus,
  Star,
  Radio,
  Cpu,
  Copy,
  Globe,
  Download,
  Sparkles,
  X,
  ExternalLink,
  Palette,
  Check,
} from 'lucide-react';
import gsap from 'gsap';
import aetherLogo from '../../assets/logo.png';
import { Button } from '../ui/Button';
import { Badge } from '../ui/Badge';
import { useTranslation } from '../../lib/i18n';
import { useProfileStore } from '../../stores/profileStore';
import { useProxyStore } from '../../stores/proxyStore';
import { useUserStore } from '../../stores/userStore';
import { useUpdateStore } from '../../stores/updateStore';
import { useUIStore, APP_STYLE_OPTIONS } from '../../stores/uiStore';
import { cn } from '../../lib/utils';

export type NavTab = 
  | 'profiles'
  | 'proxies'
  | 'automation'
  | 'synchronizer'
  | 'extensions'
  | 'activity'
  | 'settings';

interface AppShellProps {
  currentTab: NavTab;
  onTabChange: (tab: NavTab) => void;
  children: React.ReactNode;
}

export const AppShell: React.FC<AppShellProps> = ({
  currentTab,
  onTabChange,
  children,
}) => {
  const [collapsed, setCollapsed] = useState(false);
  const {
    profiles,
    openCreateModal,
    openBulkCreateModal,
    setSelectedProfileId,
    setStatusFilter,
    statusFilter,
  } = useProfileStore();
  const { proxies } = useProxyStore();
  const { name, openNamePrompt } = useUserStore();
  const {
    updateInfo,
    dismissed,
    isPreviewMode,
    checkForUpdates,
    dismissUpdate,
    reopenUpdateBanner,
    openReleasePage,
  } = useUpdateStore();
  const mainContentRef = useRef<HTMLDivElement>(null);
  const sidebarNavRef = useRef<HTMLElement>(null);

  // Automatic silent update check shortly after launch
  useEffect(() => {
    const timer = setTimeout(() => {
      checkForUpdates(true);
    }, 1500);
    return () => clearTimeout(timer);
  }, [checkForUpdates]);

  // Initial staggered sidebar nav entrance animation
  useEffect(() => {
    const nav = sidebarNavRef.current;
    if (!nav) return;
    const buttons = nav.querySelectorAll('button');
    if (buttons.length === 0) return;
    gsap.fromTo(
      buttons,
      { opacity: 0, x: -10 },
      { opacity: 1, x: 0, duration: 0.28, stagger: 0.035, ease: 'power2.out', clearProps: 'transform,opacity' }
    );
  }, []);

  const runningCount = profiles.filter((p) => p.status === 'running').length;
  const idleCount = profiles.filter((p) => p.status === 'idle' || !p.status).length;
  const errorCount = profiles.filter((p) => p.status === 'error').length;
  const activeProxiesCount = proxies.filter((p) => p.status === 'active').length;

  // GSAP tab switch transition (with cleanup & clearProps so fixed descendants aren't trapped)
  useEffect(() => {
    const el = mainContentRef.current;
    if (!el) return;
    gsap.killTweensOf(el);
    gsap.fromTo(
      el,
      { opacity: 0, y: 10, scale: 0.996 },
      {
        opacity: 1,
        y: 0,
        scale: 1,
        duration: 0.24,
        ease: 'power3.out',
        clearProps: 'transform,opacity',
      }
    );
  }, [currentTab]);

  const favoriteCount = profiles.filter((p) => p.isFavorite).length;
  const proxiedCount = profiles.filter((p) => !!p.proxyId).length;
  const { t, language, setLanguage } = useTranslation();
  const { appStyle, setAppStyle } = useUIStore();
  const [styleMenuOpen, setStyleMenuOpen] = useState(false);
  const styleMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (styleMenuRef.current && !styleMenuRef.current.contains(e.target as Node)) {
        setStyleMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setStyleMenuOpen(false);
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, []);

  const activeStyleMeta = APP_STYLE_OPTIONS.find((s) => s.id === appStyle) ?? APP_STYLE_OPTIONS[0];

  const navItems = [
    { id: 'profiles' as NavTab, label: t.nav.allProfiles, icon: Users, count: profiles.length },
    { id: 'favorites' as any, label: t.nav.favorites, icon: Star, count: favoriteCount },
    { id: 'proxies' as NavTab, label: t.nav.proxies, icon: ShieldCheck, count: proxies.length },
    { id: 'synchronizer' as NavTab, label: t.nav.synchronizer, icon: Layers },
    { id: 'automation' as NavTab, label: t.nav.automation, icon: Zap },
    { id: 'extensions' as NavTab, label: t.nav.extensions, icon: Puzzle },
    { id: 'activity' as NavTab, label: t.nav.activity, icon: History },
    { id: 'settings' as NavTab, label: t.nav.settings, icon: Settings },
  ];

  return (
    <div className="fixed inset-0 w-full h-full flex overflow-hidden bg-background text-foreground select-none">
      {/* Theme-aware Sidebar */}
      <aside
        className={`flex flex-col border-r border-border bg-card transition-all duration-200 z-20 shrink-0 ${
          collapsed ? 'w-16' : 'w-60 xl:w-64'
        }`}
      >
        {/* Brand / Logo lockup */}
        <div className="flex items-center justify-between px-4 pt-5 pb-4 shrink-0">
          <div className="flex items-center gap-3.5 overflow-hidden">
            <img
              src={aetherLogo}
              alt="Aether"
              className={cn(
                "object-contain shrink-0 drop-shadow-md select-none transition-transform duration-300 ease-out hover:scale-105 hover:rotate-3",
                collapsed ? "h-10 w-10 mx-auto" : "h-13 w-13"
              )}
            />
            {!collapsed && (
              <div className="flex flex-col truncate select-none">
                <span className="text-[20px] font-black tracking-wider text-foreground uppercase leading-none font-sans">
                  Aether
                </span>
                <span className="text-[11.5px] font-extrabold text-foreground tracking-[0.28em] uppercase leading-none mt-2 opacity-90">
                  Antidetect
                </span>
              </div>
            )}
          </div>
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setCollapsed(!collapsed)}
            className="group h-8 w-8 text-muted-foreground hover:text-foreground hover:bg-accent shrink-0 ml-1"
            title={collapsed ? t.nav.expandSidebar : t.nav.collapseSidebar}
          >
            {collapsed ? (
              <ChevronRight className="w-4 h-4 transition-transform duration-200 group-hover:translate-x-0.5" />
            ) : (
              <ChevronLeft className="w-4 h-4 transition-transform duration-200 group-hover:-translate-x-0.5" />
            )}
          </Button>
        </div>

        {/* Prominent "Create Profile" button themed to active primary accent */}
        <div className="px-3 pb-3.5 pt-1 shrink-0">
          <button
            onClick={openCreateModal}
            className="group relative overflow-hidden w-full h-10 rounded-lg bg-primary hover:bg-primary/90 hover:shadow-md active:scale-[0.96] text-primary-foreground flex items-center justify-center gap-2 shadow-sm transition-all duration-200 ease-out cursor-pointer select-none px-2 font-black"
            title={t.nav.createProfile}
          >
            <PlusCircle className="w-5 h-5 text-primary-foreground stroke-[2.5] shrink-0 transition-transform duration-300 ease-out group-hover:rotate-90 group-hover:scale-110" />
            {!collapsed && (
              <span className="truncate text-[15.5px] font-black tracking-tight leading-none text-primary-foreground transition-transform duration-200 group-hover:translate-x-0.5">
                Create Profile
              </span>
            )}
          </button>
        </div>

        {/* Navigation Items */}
        <nav ref={sidebarNavRef} className="flex-1 px-2.5 py-1 space-y-0.5 overflow-y-auto">
          {navItems.map((item) => {
            const Icon = item.icon;
            const isFav = item.id === ('favorites' as any);
            const active = isFav
              ? currentTab === 'profiles' && statusFilter === 'favorites'
              : currentTab === item.id && statusFilter !== 'favorites';

            return (
              <button
                key={item.id}
                onClick={() => {
                  if (isFav) {
                    onTabChange('profiles');
                    setSelectedProfileId(null);
                    setStatusFilter('favorites');
                  } else {
                    onTabChange(item.id as NavTab);
                    if (item.id === 'profiles') {
                      setSelectedProfileId(null);
                      setStatusFilter(null);
                    }
                  }
                }}
                className={cn(
                  'group relative flex items-center w-full h-8.5 px-3 rounded-md text-xs font-medium justify-start transition-all duration-150 ease-out active:scale-[0.97] cursor-pointer',
                  active
                    ? 'bg-accent text-foreground font-semibold border border-border shadow-xs'
                    : 'text-muted-foreground hover:text-foreground hover:bg-secondary/70 hover:translate-x-0.5'
                )}
                title={collapsed ? item.label : undefined}
              >
                {active && (
                  <span className="absolute left-0.5 top-1/2 -translate-y-1/2 w-0.5 h-4 rounded-full bg-primary animate-in fade-in-0 zoom-in-95" />
                )}
                <Icon className={cn('w-4 h-4 shrink-0 transition-transform duration-200 group-hover:scale-110', active ? 'text-primary' : 'text-muted-foreground group-hover:text-foreground')} />
                {!collapsed && (
                  <span className="ml-2.5 truncate text-left flex-1">{item.label}</span>
                )}
                {!collapsed && item.count !== undefined && (
                  <span className="ml-auto text-[11px] font-mono text-muted-foreground font-medium">
                    {item.count}
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        {/* Bottom System Monitor */}
        {!collapsed && (
          <div className="p-3 border-t border-border bg-card space-y-1.5 shrink-0">
            <div className="flex items-center justify-between text-[11px] text-muted-foreground">
              <span className="flex items-center gap-1.5">
                <span className="relative flex h-3.5 w-3.5 items-center justify-center">
                  {runningCount > 0 && (
                    <span className="animate-ping absolute inline-flex h-2.5 w-2.5 rounded-full bg-emerald-400 opacity-50" />
                  )}
                  <Cpu className={cn('w-3.5 h-3.5 relative', runningCount > 0 && 'text-emerald-400')} />
                </span>
                Active Sessions
              </span>
              <span className="font-mono text-foreground font-semibold">{runningCount}</span>
            </div>
            <div className="flex items-center justify-between text-[11px] text-muted-foreground">
              <span className="flex items-center gap-1.5">
                <ShieldCheck className="w-3.5 h-3.5 text-emerald-400" />
                Proxies Alive
              </span>
              <span className="font-mono text-foreground font-semibold">{activeProxiesCount}</span>
            </div>
          </div>
        )}
      </aside>

      {/* Main View Area */}
      <div className="flex-1 flex flex-col min-w-0 bg-background overflow-hidden">
        {/* Top Header */}
        <header className="h-14 px-5 sm:px-6 border-b border-border flex items-center justify-between shrink-0 bg-background/90 backdrop-blur-xs gap-4 relative z-30">
          <div className="flex items-center gap-3.5 min-w-0">
            {collapsed ? (
              <img
                src={aetherLogo}
                alt="Aether"
                className="h-8 w-8 object-contain shrink-0 drop-shadow-sm select-none"
              />
            ) : null}
            <h1
              key={currentTab}
              className="text-sm sm:text-base font-bold text-foreground uppercase tracking-wider truncate animate-in fade-in-0 slide-in-from-left-2"
            >
              {currentTab === 'profiles'
                ? t.nav.allProfiles
                : currentTab === 'proxies'
                ? t.nav.proxies
                : currentTab === 'automation'
                ? t.nav.automation
                : currentTab === 'synchronizer'
                ? t.nav.synchronizer
                : currentTab === 'extensions'
                ? t.nav.extensions
                : currentTab === 'activity'
                ? t.nav.activity
                : t.nav.settings}
            </h1>
            {runningCount > 0 && (
              <Badge variant="success" className="shrink-0 text-[10px] px-2 py-0.5">
                <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse inline-block" />
                {runningCount} {t.nav.activeSessionsBadge}
              </Badge>
            )}
          </div>

          <div className="flex items-center gap-2.5 shrink-0">
            {/* Update Available Quick Pill */}
            {updateInfo?.updateAvailable && (
              <Button
                variant="outline"
                size="sm"
                onClick={() => (dismissed ? reopenUpdateBanner() : openReleasePage())}
                className="group h-8 px-2.5 text-xs font-semibold gap-1.5 border-primary/50 bg-primary/10 text-primary hover:bg-primary/20 animate-glow-border"
                title={t.settings.updateAvailableBadge}
              >
                <Sparkles className="w-3.5 h-3.5 animate-pulse" />
                <span className="hidden md:inline font-mono">
                  {updateInfo.tagName}
                </span>
              </Button>
            )}

            {/* User Name Pill */}
            <Button
              variant="outline"
              size="sm"
              onClick={openNamePrompt}
              className="group h-8 gap-2 text-xs font-medium border-border hover:bg-secondary/60 transition-all"
              title={t.nav.changeName}
            >
              <div className="w-4 h-4 rounded-full bg-secondary flex items-center justify-center text-foreground font-semibold text-[10px] transition-transform duration-200 group-hover:scale-110">
                {name ? name.charAt(0).toUpperCase() : <User className="w-3 h-3 text-muted-foreground" />}
              </div>
              <span className="max-w-[110px] truncate text-foreground">
                {name || t.nav.enterName}
              </span>
            </Button>

            {/* Quick 1-Click Style Switcher */}
            <div ref={styleMenuRef} className="relative">
              <Button
                variant="outline"
                size="sm"
                onClick={() => setStyleMenuOpen((o) => !o)}
                className="group h-8 px-2.5 text-xs font-medium gap-1.5 border-border hover:bg-secondary/60 transition-all"
                title={language === 'pl' ? 'Zmień styl interfejsu' : 'Switch interface style'}
              >
                <span
                  className="w-2.5 h-2.5 rounded-full border border-border shrink-0"
                  style={{ backgroundColor: activeStyleMeta.preview.primary }}
                />
                <Palette className="w-3.5 h-3.5 text-muted-foreground group-hover:text-foreground transition-colors" />
                <span className="hidden lg:inline font-mono text-[11px] text-foreground">
                  {language === 'pl' ? activeStyleMeta.label : activeStyleMeta.labelEn}
                </span>
              </Button>

              {styleMenuOpen && (
                <div className="absolute right-0 top-full mt-2 w-72 rounded-xl border border-border bg-popover text-popover-foreground shadow-2xl p-2 z-50 animate-in fade-in-0 zoom-in-95">
                  <div className="px-2 py-1.5 border-b border-border mb-1.5 flex items-center justify-between">
                    <span className="text-[11px] font-mono uppercase tracking-wider text-muted-foreground">
                      {language === 'pl' ? 'Styl interfejsu' : 'Interface Style'}
                    </span>
                    <span className="text-[10px] font-mono text-muted-foreground">
                      {APP_STYLE_OPTIONS.length} {language === 'pl' ? 'motywów' : 'presets'}
                    </span>
                  </div>
                  <div className="grid grid-cols-1 gap-1 max-h-80 overflow-y-auto">
                    {APP_STYLE_OPTIONS.map((opt) => {
                      const selected = appStyle === opt.id;
                      return (
                        <button
                          key={opt.id}
                          type="button"
                          onClick={() => {
                            setAppStyle(opt.id);
                            setStyleMenuOpen(false);
                          }}
                          className={cn(
                            'w-full flex items-center justify-between gap-2.5 px-2.5 py-2 rounded-lg text-left text-xs transition-colors cursor-pointer border',
                            selected
                              ? 'bg-accent border-primary/50 text-foreground font-semibold'
                              : 'border-transparent hover:bg-secondary/70 text-foreground/90'
                          )}
                        >
                          <div className="flex items-center gap-2.5 min-w-0">
                            <span
                              className="w-7 h-5 rounded border shrink-0 flex overflow-hidden"
                              style={{
                                backgroundColor: opt.preview.bg,
                                borderColor: opt.preview.border,
                              }}
                            >
                              <span
                                className="w-2 h-full"
                                style={{ backgroundColor: opt.preview.sidebar }}
                              />
                              <span className="flex-1 flex items-center justify-center">
                                <span
                                  className="w-2.5 h-2 rounded-xs"
                                  style={{ backgroundColor: opt.preview.primary }}
                                />
                              </span>
                            </span>
                            <span className="truncate">
                              {language === 'pl' ? opt.label : opt.labelEn}
                            </span>
                          </div>
                          <div className="flex items-center gap-1.5 shrink-0">
                            <span className="text-[9.5px] font-mono uppercase px-1.5 py-0.5 rounded bg-secondary text-muted-foreground">
                              {opt.mode}
                            </span>
                            {selected && <Check className="w-3.5 h-3.5 text-primary" />}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>

            {/* Language Switcher */}
            <Button
              variant="outline"
              size="sm"
              onClick={() => setLanguage(language === 'pl' ? 'en' : 'pl')}
              className="group h-8 px-2.5 text-xs font-semibold gap-1.5 border-border hover:bg-secondary/60 transition-all"
              title={language === 'pl' ? 'Switch to English' : 'Switch to Polish'}
            >
              <Globe className="w-3.5 h-3.5 text-muted-foreground transition-transform duration-500 ease-out group-hover:rotate-180 group-hover:text-foreground" />
              <span className="font-mono text-[11px] font-bold text-foreground">
                {language.toUpperCase()}
              </span>
            </Button>

            {currentTab === 'profiles' && (
              <div className="flex items-center gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  onClick={openBulkCreateModal}
                  className="group h-8 text-xs gap-1.5 font-medium"
                >
                  <Copy className="w-3.5 h-3.5 text-muted-foreground transition-transform duration-200 group-hover:-translate-y-0.5 group-hover:text-foreground" />
                  <span className="hidden sm:inline">{t.nav.bulkGenerate}</span>
                </Button>
                <Button
                  variant="default"
                  size="sm"
                  onClick={openCreateModal}
                  className="group h-8 text-xs gap-1.5 font-semibold"
                >
                  <Plus className="w-3.5 h-3.5 transition-transform duration-200 group-hover:rotate-90" />
                  <span>{t.nav.newProfile}</span>
                </Button>
              </div>
            )}
          </div>
        </header>

        {/* Content Body */}
        <main ref={mainContentRef} className="flex-1 overflow-hidden relative flex flex-col min-w-0 bg-background">
          {children}
        </main>

        {/* Floating Animated Update Notification Toast */}
        {updateInfo?.updateAvailable && !dismissed && (
          <div className="fixed bottom-5 right-5 z-50 w-96 max-w-[calc(100vw-2.5rem)] rounded-xl border border-primary/40 bg-popover/95 backdrop-blur-md p-4 shadow-2xl animate-in fade-in-0 slide-in-from-bottom-2 zoom-in-95 animate-glow-border">
            <div className="flex items-start gap-3">
              <div className="w-9 h-9 rounded-lg bg-primary/15 border border-primary/30 flex items-center justify-center text-primary shrink-0 mt-0.5">
                <Download className="w-4 h-4 animate-bounce" />
              </div>

              <div className="flex-1 min-w-0 space-y-1">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="text-xs font-bold text-foreground truncate">
                      {t.settings.updateAvailableBadge}
                    </span>
                    <Badge variant="outline" className="font-mono text-[10px] border-primary/40 text-primary px-1.5 py-0">
                      {updateInfo.tagName}
                    </Badge>
                    {isPreviewMode && (
                      <Badge variant="secondary" className="text-[9px] px-1 py-0">
                        PREVIEW
                      </Badge>
                    )}
                  </div>
                  <button
                    onClick={dismissUpdate}
                    className="text-muted-foreground hover:text-foreground transition-colors p-0.5 rounded cursor-pointer"
                    title={t.settings.dismissUpdate}
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>

                <p className="text-[11px] text-muted-foreground font-mono">
                  v{updateInfo.currentVersion} → v{updateInfo.latestVersion}
                </p>

                {updateInfo.body && (
                  <p className="text-[11px] text-foreground/80 line-clamp-2 leading-relaxed pt-0.5">
                    {updateInfo.body.replace(/[#*`]/g, '').trim()}
                  </p>
                )}

                <div className="flex items-center gap-2 pt-2">
                  <Button
                    size="sm"
                    onClick={() => openReleasePage(updateInfo.downloadUrl || updateInfo.htmlUrl)}
                    className="h-7 text-[11px] px-3 gap-1.5 font-semibold"
                  >
                    <Download className="w-3 h-3" />
                    {t.settings.downloadUpdate}
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => openReleasePage(updateInfo.htmlUrl)}
                    className="h-7 text-[11px] px-2.5 gap-1"
                  >
                    <ExternalLink className="w-3 h-3" />
                    {t.settings.viewOnGithub}
                  </Button>
                </div>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
