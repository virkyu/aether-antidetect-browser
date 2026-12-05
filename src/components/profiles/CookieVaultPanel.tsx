import React, { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Cookie,
  RefreshCw,
  Upload,
  Download,
  Trash2,
  Search,
  Copy,
  Check,
  ClipboardPaste,
  FileCode2,
  Play,
  AlertCircle,
} from 'lucide-react';
import { cn } from '../../lib/utils';
import type { Profile } from '../../types/profile';

export interface BrowserCookie {
  name: string;
  value: string;
  domain: string;
  path: string;
  expires?: number;
  httpOnly: boolean;
  secure: boolean;
  sameSite?: string;
  session: boolean;
  hostOnly?: boolean;
}

interface CookieSnapshotResponse {
  cookies: BrowserCookie[];
  isRunning: boolean;
  fromCache: boolean;
  hasPending: boolean;
  pendingCount: number;
}

interface CookieImportResult {
  imported: number;
  skipped: number;
  detectedFormat: string;
  queued: boolean;
  cookies: BrowserCookie[];
}

interface CookieExportResult {
  json: string;
  netscape: string;
  count: number;
  fromCache: boolean;
}

interface CookieVaultPanelProps {
  profile: Profile;
  onStartProfile: (id: string) => Promise<void>;
}

type VaultTab = 'overview' | 'import' | 'export';

function detectImportPreview(raw: string): { label: string; valid: boolean } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { label: 'OCZEKIWANIE NA DANE (JSON / NETSCAPE .TXT)', valid: false };
  }
  if (trimmed.startsWith('[') || trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed);
      const list = Array.isArray(parsed)
        ? parsed
        : Array.isArray(parsed?.cookies)
          ? parsed.cookies
          : null;
      if (list) {
        return { label: `AUTO: JSON · ${list.length} WPISÓW`, valid: list.length > 0 };
      }
      return { label: 'JSON: WYMAGANA TABLICA LUB POLE "cookies"', valid: false };
    } catch {
      return { label: 'BŁĄD SKŁADNI JSON', valid: false };
    }
  }
  const lines = trimmed
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && (!l.startsWith('#') || l.startsWith('#HttpOnly_')));
  const tabValid = lines.filter((l) => l.split('\t').length >= 7).length;
  if (tabValid > 0) {
    return { label: `AUTO: NETSCAPE · ${tabValid} LINII`, valid: true };
  }
  return { label: 'NIEZNANY FORMAT (UŻYJ JSON LUB TAB-SEPARATED NETSCAPE)', valid: false };
}

function formatExpiry(cookie: BrowserCookie): string {
  if (cookie.session || !cookie.expires || cookie.expires <= 0) {
    return 'Sesja';
  }
  const ms = cookie.expires > 1e12 ? cookie.expires : cookie.expires * 1000;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleDateString('pl-PL', {
    day: '2-digit',
    month: '2-digit',
    year: '2-digit',
  });
}

export const CookieVaultPanel: React.FC<CookieVaultPanelProps> = ({
  profile,
  onStartProfile,
}) => {
  const [activeTab, setActiveTab] = useState<VaultTab>('overview');
  const [cookies, setCookies] = useState<BrowserCookie[]>([]);
  const [isLive, setIsLive] = useState(profile.status === 'running');
  const [hasPending, setHasPending] = useState(false);
  const [pendingCount, setPendingCount] = useState(0);
  const [isLoading, setIsLoading] = useState(false);

  const [search, setSearch] = useState('');
  const [selectedDomain, setSelectedDomain] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const [importText, setImportText] = useState('');
  const [isImporting, setIsImporting] = useState(false);

  const [exportFormat, setExportFormat] = useState<'json' | 'netscape'>('json');
  const [exportData, setExportData] = useState<CookieExportResult | null>(null);

  const [statusNotice, setStatusNotice] = useState<{
    type: 'ok' | 'err';
    text: string;
  } | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);

  const loadCookies = useCallback(async () => {
    setIsLoading(true);
    try {
      const snap = await invoke<CookieSnapshotResponse>('get_profile_cookies', {
        id: profile.id,
      });
      setCookies(snap.cookies || []);
      setIsLive(snap.isRunning);
      setHasPending(snap.hasPending);
      setPendingCount(snap.pendingCount);
    } catch (err) {
      setStatusNotice({ type: 'err', text: String(err) });
    } finally {
      setIsLoading(false);
    }
  }, [profile.id]);

  const loadExport = useCallback(async () => {
    try {
      const res = await invoke<CookieExportResult>('export_profile_cookies', {
        id: profile.id,
      });
      setExportData(res);
    } catch (err) {
      setStatusNotice({ type: 'err', text: String(err) });
    }
  }, [profile.id]);

  useEffect(() => {
    let cancelled = false;
    invoke<CookieSnapshotResponse>('get_profile_cookies', { id: profile.id })
      .then((snap) => {
        if (cancelled) return;
        setCookies(snap.cookies || []);
        setIsLive(snap.isRunning);
        setHasPending(snap.hasPending);
        setPendingCount(snap.pendingCount);
      })
      .catch((err) => {
        if (!cancelled) setStatusNotice({ type: 'err', text: String(err) });
      });
    return () => {
      cancelled = true;
    };
  }, [profile.id, profile.status]);

  const copyValue = (text: string, key: string) => {
    navigator.clipboard.writeText(text);
    setCopiedKey(key);
    setTimeout(() => {
      setCopiedKey((curr) => (curr === key ? null : curr));
    }, 1500);
  };

  const domainCounts = useMemo(() => {
    const map = new Map<string, number>();
    for (const c of cookies) {
      const clean = c.domain.replace(/^\./, '') || c.domain;
      map.set(clean, (map.get(clean) || 0) + 1);
    }
    return Array.from(map.entries()).sort((a, b) => b[1] - a[1]);
  }, [cookies]);

  const filteredCookies = useMemo(() => {
    const q = search.trim().toLowerCase();
    return cookies.filter((c) => {
      const cleanDomain = c.domain.replace(/^\./, '');
      if (selectedDomain && cleanDomain !== selectedDomain) return false;
      if (!q) return true;
      return (
        c.domain.toLowerCase().includes(q) ||
        c.name.toLowerCase().includes(q) ||
        c.value.toLowerCase().includes(q)
      );
    });
  }, [cookies, search, selectedDomain]);

  const httpOnlyCount = useMemo(
    () => cookies.filter((c) => c.httpOnly).length,
    [cookies]
  );
  const secureCount = useMemo(
    () => cookies.filter((c) => c.secure).length,
    [cookies]
  );

  const importPreview = useMemo(() => detectImportPreview(importText), [importText]);

  const handleImportSubmit = async () => {
    if (!importText.trim()) return;
    setIsImporting(true);
    setStatusNotice(null);
    try {
      const res = await invoke<CookieImportResult>('import_profile_cookies', {
        id: profile.id,
        raw: importText,
      });
      setCookies(res.cookies);
      setImportText('');
      setActiveTab('overview');
      const skipNote = res.skipped > 0 ? ` (pominięto: ${res.skipped})` : '';
      setStatusNotice({
        type: 'ok',
        text: res.queued
          ? `Zapisano ${res.imported} ciasteczek (${res.detectedFormat.toUpperCase()}) w kolejce startowej${skipNote}.`
          : `Wstrzyknięto ${res.imported} ciasteczek na żywo do Chromium (${res.detectedFormat.toUpperCase()})${skipNote}.`,
      });
      await loadCookies();
    } catch (err) {
      setStatusNotice({ type: 'err', text: String(err) });
    } finally {
      setIsImporting(false);
    }
  };

  const handleClearAll = async () => {
    setConfirmClear(false);
    setStatusNotice(null);
    try {
      await invoke('clear_profile_cookies', { id: profile.id });
      setCookies([]);
      setHasPending(false);
      setPendingCount(0);
      setExportData(null);
      setStatusNotice({
        type: 'ok',
        text: isLive
          ? 'Wyczyszczono wszystkie ciasteczka w działającym Chromium.'
          : 'Usunięto zapisaną kolejkę i cache ciasteczek.',
      });
    } catch (err) {
      setStatusNotice({ type: 'err', text: String(err) });
    }
  };

  const handlePasteClipboard = async () => {
    try {
      const txt = await navigator.clipboard.readText();
      if (txt) setImportText(txt);
    } catch (err) {
      setStatusNotice({ type: 'err', text: `Nie udało się odczytać schowka: ${String(err)}` });
    }
  };

  const handleFilePick = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    setImportText(text);
    e.target.value = '';
  };

  const handleDownloadExport = () => {
    if (!exportData) return;
    const content = exportFormat === 'json' ? exportData.json : exportData.netscape;
    const ext = exportFormat === 'json' ? 'json' : 'txt';
    const safeName = (profile.name || profile.id).replace(/[^a-zA-Z0-9_-]+/g, '_');
    const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${safeName}_cookies.${ext}`;
    a.click();
    URL.revokeObjectURL(url);
  };

  return (
    <div className="bg-[#0d0d0d] border border-[#1f1f1f] rounded-xl overflow-hidden">
      {/* Header */}
      <div className="px-5 py-3.5 border-b border-[#1f1f1f] bg-[#0a0a0a] flex items-center justify-between gap-3 flex-wrap">
        <div className="flex items-center gap-3 min-w-0">
          <div className="w-8 h-8 rounded-lg bg-[#141414] border border-[#242424] flex items-center justify-center text-zinc-200 shrink-0">
            <Cookie className="w-4 h-4" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <span className="text-sm font-semibold text-[#fafafa] tracking-tight">
                Sesja i Ciasteczka
              </span>
              <span
                className={cn(
                  'px-2 py-0.5 rounded text-[10px] font-mono font-semibold uppercase tracking-wider border',
                  isLive
                    ? 'bg-[#fafafa] text-[#080808] border-[#fafafa]'
                    : 'bg-[#141414] text-zinc-400 border-[#262626]'
                )}
              >
                {isLive ? 'LIVE CDP' : 'OFFLINE CACHE'}
              </span>
              {hasPending && pendingCount > 0 && (
                <span className="px-2 py-0.5 rounded text-[10px] font-mono font-medium uppercase tracking-wider bg-[#141414] text-zinc-200 border border-[#2e2e2e]">
                  KOLEJKA START: {pendingCount}
                </span>
              )}
            </div>
            <p className="text-[11px] text-zinc-500 mt-0.5">
              {isLive
                ? 'Bezpośredni odczyt i wstrzykiwanie przez Chrome DevTools Protocol'
                : 'Import zostanie wstrzyknięty automatycznie przy kolejnym starcie przeglądarki'}
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <div className="inline-flex rounded-md border border-[#242424] bg-[#080808] overflow-hidden">
            {([
              { id: 'overview', label: `Przegląd (${cookies.length})` },
              { id: 'import', label: 'Import' },
              { id: 'export', label: 'Eksport' },
            ] as const).map((tab, idx) => (
              <button
                key={tab.id}
                type="button"
                onClick={() => {
                  setActiveTab(tab.id);
                  if (tab.id === 'export') {
                    void loadExport();
                  }
                }}
                className={cn(
                  'h-7 px-3 text-[11px] font-mono transition-colors cursor-pointer',
                  idx > 0 && 'border-l border-[#242424]',
                  activeTab === tab.id
                    ? 'bg-[#1a1a1a] text-[#fafafa] font-semibold'
                    : 'text-zinc-500 hover:text-zinc-200'
                )}
              >
                {tab.label}
              </button>
            ))}
          </div>

          <button
            type="button"
            onClick={loadCookies}
            disabled={isLoading}
            className="h-7 w-7 rounded-md border border-[#242424] bg-[#111111] hover:bg-[#1a1a1a] text-zinc-400 hover:text-white flex items-center justify-center transition-colors cursor-pointer disabled:opacity-50"
            title="Odśwież stan ciasteczek"
          >
            <RefreshCw className={cn('w-3.5 h-3.5', isLoading && 'animate-spin')} />
          </button>
        </div>
      </div>

      {/* Hairline 4-Cell Summary Grid */}
      <div className="grid grid-cols-2 sm:grid-cols-4 gap-px bg-[#1f1f1f] border-b border-[#1f1f1f]">
        <div className="bg-[#0d0d0d] px-4 py-3">
          <div className="text-[10px] font-mono uppercase tracking-wider text-zinc-500">
            CIASTECZKA
          </div>
          <div className="text-base font-mono font-bold text-[#fafafa] tabular-nums mt-0.5">
            {cookies.length}
          </div>
        </div>
        <div className="bg-[#0d0d0d] px-4 py-3">
          <div className="text-[10px] font-mono uppercase tracking-wider text-zinc-500">
            DOMENY
          </div>
          <div className="text-base font-mono font-bold text-[#fafafa] tabular-nums mt-0.5">
            {domainCounts.length}
          </div>
        </div>
        <div className="bg-[#0d0d0d] px-4 py-3">
          <div className="text-[10px] font-mono uppercase tracking-wider text-zinc-500">
            HTTPONLY
          </div>
          <div className="text-base font-mono font-bold text-[#fafafa] tabular-nums mt-0.5">
            {httpOnlyCount}
          </div>
        </div>
        <div className="bg-[#0d0d0d] px-4 py-3">
          <div className="text-[10px] font-mono uppercase tracking-wider text-zinc-500">
            SECURE
          </div>
          <div className="text-base font-mono font-bold text-[#fafafa] tabular-nums mt-0.5">
            {secureCount}
          </div>
        </div>
      </div>

      {/* Inline Status Notice */}
      {statusNotice && (
        <div
          className={cn(
            'px-5 py-2.5 border-b border-[#1f1f1f] text-xs font-mono flex items-center justify-between gap-3',
            statusNotice.type === 'ok'
              ? 'bg-[#111111] text-zinc-200'
              : 'bg-[#160f0f] text-zinc-200 border-l-2 border-l-white'
          )}
        >
          <span className="flex items-center gap-2">
            {statusNotice.type === 'ok' ? (
              <Check className="w-3.5 h-3.5 text-white shrink-0" />
            ) : (
              <AlertCircle className="w-3.5 h-3.5 text-white shrink-0" />
            )}
            <span>{statusNotice.text}</span>
          </span>
          <button
            type="button"
            onClick={() => setStatusNotice(null)}
            className="text-[11px] text-zinc-500 hover:text-white cursor-pointer"
          >
            Zamknij
          </button>
        </div>
      )}

      {/* TAB 1: OVERVIEW */}
      {activeTab === 'overview' && (
        <div className="p-4 sm:p-5 space-y-3.5">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="relative flex-1 min-w-[200px]">
              <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-3 top-1/2 -translate-y-1/2" />
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="Filtruj po domenie lub nazwie ciasteczka..."
                className="w-full h-8 pl-8 pr-3 rounded-md bg-[#080808] border border-[#242424] text-xs font-mono text-zinc-100 placeholder:text-zinc-600 focus:outline-none focus:border-[#444]"
              />
            </div>

            <div className="flex items-center gap-2">
              {!isLive && (
                <button
                  type="button"
                  onClick={() => onStartProfile(profile.id)}
                  className="h-8 px-3 rounded-md bg-[#fafafa] hover:bg-zinc-200 text-[#080808] text-xs font-semibold flex items-center gap-1.5 transition-colors cursor-pointer"
                >
                  <Play className="w-3.5 h-3.5 fill-current" />
                  <span>Uruchom profil</span>
                </button>
              )}

              {cookies.length > 0 && !confirmClear && (
                <button
                  type="button"
                  onClick={() => setConfirmClear(true)}
                  className="h-8 px-3 rounded-md border border-[#242424] bg-[#121212] hover:bg-[#1a1a1a] text-zinc-300 hover:text-white text-xs font-medium flex items-center gap-1.5 transition-colors cursor-pointer"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  <span>Wyczyść cookies</span>
                </button>
              )}

              {confirmClear && (
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={handleClearAll}
                    className="h-8 px-3 rounded-md bg-[#fafafa] text-[#080808] text-xs font-semibold cursor-pointer"
                  >
                    Potwierdź usunięcie
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmClear(false)}
                    className="h-8 px-2.5 rounded-md border border-[#242424] bg-[#121212] text-zinc-400 hover:text-white text-xs cursor-pointer"
                  >
                    Anuluj
                  </button>
                </div>
              )}
            </div>
          </div>

          {/* Top Domain Quick Chips */}
          {domainCounts.length > 0 && (
            <div className="flex items-center gap-1.5 flex-wrap">
              <button
                type="button"
                onClick={() => setSelectedDomain(null)}
                className={cn(
                  'px-2 py-1 rounded text-[11px] font-mono border transition-colors cursor-pointer',
                  selectedDomain === null
                    ? 'bg-[#fafafa] text-[#080808] border-[#fafafa] font-semibold'
                    : 'bg-[#121212] text-zinc-400 border-[#222222] hover:text-white'
                )}
              >
                Wszystkie ({cookies.length})
              </button>
              {domainCounts.slice(0, 12).map(([dom, cnt]) => (
                <button
                  key={dom}
                  type="button"
                  onClick={() => setSelectedDomain((curr) => (curr === dom ? null : dom))}
                  className={cn(
                    'px-2 py-1 rounded text-[11px] font-mono border transition-colors cursor-pointer',
                    selectedDomain === dom
                      ? 'bg-[#fafafa] text-[#080808] border-[#fafafa] font-semibold'
                      : 'bg-[#121212] text-zinc-400 border-[#222222] hover:text-white'
                  )}
                >
                  {dom} ({cnt})
                </button>
              ))}
            </div>
          )}

          {/* Cookie List */}
          {filteredCookies.length === 0 ? (
            <div className="border border-[#1f1f1f] rounded-lg bg-[#080808] px-4 py-8 text-center space-y-2">
              <p className="text-xs font-mono text-zinc-400">
                {cookies.length === 0
                  ? 'Brak odczytanych ciasteczek w tym profilu.'
                  : 'Brak ciasteczek pasujących do filtra.'}
              </p>
              <p className="text-[11px] text-zinc-600">
                Możesz zaimportować ciasteczka w formacie JSON lub Netscape w zakładce Import.
              </p>
            </div>
          ) : (
            <div className="border border-[#1f1f1f] rounded-lg bg-[#080808] max-h-[300px] overflow-y-auto divide-y divide-[#181818]">
              {filteredCookies.slice(0, 200).map((c, idx) => {
                const rowKey = `${c.domain}:${c.name}:${c.path}:${idx}`;
                return (
                  <div
                    key={rowKey}
                    className="px-3.5 py-2.5 flex items-center justify-between gap-3 hover:bg-[#111111] transition-colors"
                  >
                    <div className="min-w-0 flex-1 grid grid-cols-1 sm:grid-cols-[minmax(140px,1fr)_minmax(130px,1fr)_auto] items-center gap-2">
                      <span
                        className="font-mono text-[11.5px] text-zinc-400 truncate"
                        title={`${c.domain}${c.path}`}
                      >
                        {c.domain}
                      </span>
                      <span
                        className="font-mono text-xs font-semibold text-[#fafafa] truncate"
                        title={c.value}
                      >
                        {c.name}
                      </span>
                      <div className="flex items-center gap-1 flex-wrap">
                        {c.httpOnly && (
                          <span className="px-1.5 py-0.5 rounded text-[9.5px] font-mono bg-[#161616] border border-[#262626] text-zinc-300">
                            HTTPONLY
                          </span>
                        )}
                        {c.secure && (
                          <span className="px-1.5 py-0.5 rounded text-[9.5px] font-mono bg-[#161616] border border-[#262626] text-zinc-300">
                            SECURE
                          </span>
                        )}
                        {c.sameSite && (
                          <span className="px-1.5 py-0.5 rounded text-[9.5px] font-mono bg-[#161616] border border-[#262626] text-zinc-400 uppercase">
                            {c.sameSite}
                          </span>
                        )}
                      </div>
                    </div>

                    <div className="flex items-center gap-2.5 shrink-0">
                      <span className="font-mono text-[11px] text-zinc-500 tabular-nums hidden md:inline">
                        {formatExpiry(c)}
                      </span>
                      <button
                        type="button"
                        onClick={() => copyValue(c.value, rowKey)}
                        className="h-6 w-6 rounded border border-[#222222] bg-[#121212] hover:bg-[#1b1b1b] text-zinc-400 hover:text-white flex items-center justify-center transition-colors cursor-pointer"
                        title="Kopiuj wartość ciasteczka"
                      >
                        {copiedKey === rowKey ? (
                          <Check className="w-3 h-3 text-white" />
                        ) : (
                          <Copy className="w-3 h-3" />
                        )}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* TAB 2: IMPORT */}
      {activeTab === 'import' && (
        <div className="p-4 sm:p-5 space-y-3">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <span className="px-2 py-1 rounded text-[10.5px] font-mono border border-[#262626] bg-[#141414] text-zinc-300">
              {importPreview.label}
            </span>

            <div className="flex items-center gap-1.5">
              <input
                ref={fileInputRef}
                type="file"
                accept=".json,.txt"
                onChange={handleFilePick}
                className="hidden"
              />
              <button
                type="button"
                onClick={handlePasteClipboard}
                className="h-7 px-2.5 rounded-md border border-[#242424] bg-[#121212] hover:bg-[#1b1b1b] text-zinc-300 hover:text-white text-[11px] font-medium flex items-center gap-1.5 cursor-pointer"
              >
                <ClipboardPaste className="w-3.5 h-3.5" />
                <span>Wklej</span>
              </button>
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="h-7 px-2.5 rounded-md border border-[#242424] bg-[#121212] hover:bg-[#1b1b1b] text-zinc-300 hover:text-white text-[11px] font-medium flex items-center gap-1.5 cursor-pointer"
              >
                <FileCode2 className="w-3.5 h-3.5" />
                <span>Plik (.json / .txt)</span>
              </button>
            </div>
          </div>

          <textarea
            value={importText}
            onChange={(e) => setImportText(e.target.value)}
            rows={7}
            spellCheck={false}
            placeholder={'Wklej tablicę JSON (Cookie-Editor / CDP) lub linie Netscape HTTP Cookie File (.txt)...\n\nPrzykład Netscape:\n#HttpOnly_.example.com\tTRUE\t/\tTRUE\t1893456000\tsession_id\tabc123'}
            className="w-full p-3 rounded-lg bg-[#080808] border border-[#242424] text-xs font-mono text-zinc-200 placeholder:text-zinc-600 focus:outline-none focus:border-[#444] resize-y"
          />

          <div className="flex items-center justify-between gap-3 flex-wrap">
            <span className="text-[11px] text-zinc-500">
              {isLive
                ? 'Profil działa — ciasteczka trafią natychmiast do aktywnej sesji Chromium.'
                : 'Profil zatrzymany — ciasteczka zostaną automatycznie wstrzyknięte przy starcie.'}
            </span>
            <button
              type="button"
              onClick={handleImportSubmit}
              disabled={!importPreview.valid || isImporting}
              className="h-8 px-4 rounded-md bg-[#fafafa] hover:bg-zinc-200 text-[#080808] text-xs font-semibold flex items-center gap-1.5 transition-colors cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
            >
              <Upload className="w-3.5 h-3.5" />
              <span>
                {isImporting
                  ? 'Wstrzykiwanie...'
                  : isLive
                    ? 'Wstrzyknij na żywo'
                    : 'Zapisz do profilu'}
              </span>
            </button>
          </div>
        </div>
      )}

      {/* TAB 3: EXPORT */}
      {activeTab === 'export' && (
        <div className="p-4 sm:p-5 space-y-3">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="inline-flex rounded-md border border-[#242424] bg-[#080808] overflow-hidden">
              <button
                type="button"
                onClick={() => setExportFormat('json')}
                className={cn(
                  'h-7 px-3 text-[11px] font-mono cursor-pointer transition-colors',
                  exportFormat === 'json'
                    ? 'bg-[#1a1a1a] text-[#fafafa] font-semibold'
                    : 'text-zinc-500 hover:text-white'
                )}
              >
                JSON
              </button>
              <button
                type="button"
                onClick={() => setExportFormat('netscape')}
                className={cn(
                  'h-7 px-3 text-[11px] font-mono border-l border-[#242424] cursor-pointer transition-colors',
                  exportFormat === 'netscape'
                    ? 'bg-[#1a1a1a] text-[#fafafa] font-semibold'
                    : 'text-zinc-500 hover:text-white'
                )}
              >
                Netscape (.txt)
              </button>
            </div>

            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={!exportData || exportData.count === 0}
                onClick={() => {
                  if (!exportData) return;
                  copyValue(
                    exportFormat === 'json' ? exportData.json : exportData.netscape,
                    'exportCopy'
                  );
                }}
                className="h-7 px-3 rounded-md border border-[#242424] bg-[#121212] hover:bg-[#1b1b1b] text-zinc-200 text-[11px] font-medium flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
              >
                {copiedKey === 'exportCopy' ? (
                  <Check className="w-3.5 h-3.5 text-white" />
                ) : (
                  <Copy className="w-3.5 h-3.5" />
                )}
                <span>Kopiuj</span>
              </button>

              <button
                type="button"
                disabled={!exportData || exportData.count === 0}
                onClick={handleDownloadExport}
                className="h-7 px-3 rounded-md bg-[#fafafa] hover:bg-zinc-200 text-[#080808] text-[11px] font-semibold flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
              >
                <Download className="w-3.5 h-3.5" />
                <span>Pobierz plik</span>
              </button>
            </div>
          </div>

          <textarea
            readOnly
            rows={7}
            value={
              !exportData
                ? 'Generowanie eksportu...'
                : exportData.count === 0
                  ? ''
                  : exportFormat === 'json'
                    ? exportData.json
                    : exportData.netscape
            }
            placeholder="Brak ciasteczek do wyeksportowania."
            className="w-full p-3 rounded-lg bg-[#080808] border border-[#242424] text-xs font-mono text-zinc-300 focus:outline-none resize-y"
          />
        </div>
      )}
    </div>
  );
};
