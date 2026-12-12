import React, { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  History,
  Trash2,
  CheckCircle2,
  AlertTriangle,
  XCircle,
  RefreshCw,
  Download,
  Search,
} from 'lucide-react';
import { Button } from '../ui/Button';
import { Badge } from '../ui/Badge';
import { Card } from '../ui/Card';
import { useStaggerEntrance } from '../../lib/animations';
import { useTranslation } from '../../lib/i18n';
import { cn } from '../../lib/utils';

interface ActivityLogEntry {
  id: string;
  timestamp: string;
  action: string;
  entityType: string;
  entityId?: string;
  entityName?: string;
  details?: string;
  status: string;
}

type CategoryFilter = 'all' | 'profile' | 'proxy' | 'cookies' | 'error';

function formatLogTime(iso: string, locale: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(locale, {
    day: '2-digit',
    month: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

export const ActivityView: React.FC = () => {
  const { t, language } = useTranslation();
  const [logs, setLogs] = useState<ActivityLogEntry[]>([]);
  const [isLoading, setIsLoading] = useState(false);
  const [category, setCategory] = useState<CategoryFilter>('all');
  const [search, setSearch] = useState('');
  const [confirmClear, setConfirmClear] = useState(false);

  const loadLogs = useCallback(async () => {
    setIsLoading(true);
    try {
      const data = await invoke<ActivityLogEntry[]>('get_activity_logs', { limit: 250 });
      setLogs(Array.isArray(data) ? data : []);
    } catch (err) {
      console.error('Failed to fetch activity logs:', err);
    } finally {
      setIsLoading(false);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    invoke<ActivityLogEntry[]>('get_activity_logs', { limit: 250 })
      .then((data) => {
        if (!cancelled) setLogs(Array.isArray(data) ? data : []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const filteredLogs = useMemo(() => {
    const q = search.trim().toLowerCase();
    return logs.filter((item) => {
      if (category === 'error' && item.status !== 'error' && item.status !== 'warn') {
        return false;
      } else if (category !== 'all' && category !== 'error' && item.entityType !== category) {
        return false;
      }
      if (!q) return true;
      return (
        item.action.toLowerCase().includes(q) ||
        (item.entityName || '').toLowerCase().includes(q) ||
        (item.details || '').toLowerCase().includes(q)
      );
    });
  }, [logs, category, search]);

  const handleClear = async () => {
    setConfirmClear(false);
    await invoke('clear_activity_logs');
    setLogs([]);
  };

  const handleExportJson = () => {
    const blob = new Blob([JSON.stringify(filteredLogs, null, 2)], {
      type: 'application/json;charset=utf-8',
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `aether_activity_logs_${new Date().toISOString().slice(0, 10)}.json`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const activityRef = useRef<HTMLDivElement>(null);
  useStaggerEntrance(activityRef, '.aether-activity-card', [filteredLogs.length, category], {
    y: 8,
    stagger: 0.025,
  });

  return (
    <div ref={activityRef} className="flex flex-col h-full overflow-hidden p-6 max-w-5xl w-full mx-auto space-y-4 bg-background">
      <div className="flex items-center justify-between border-b border-border pb-4 gap-3 flex-wrap">
        <div>
          <h2 className="text-sm font-semibold text-foreground flex items-center gap-2">
            <History className="w-4 h-4 text-foreground" />
            <span>{t.activity.title}</span>
            <Badge variant="secondary" className="font-mono text-[10px]">
              {logs.length}
            </Badge>
          </h2>
          <p className="text-xs text-muted-foreground mt-0.5">
            {t.activity.subtitle}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={loadLogs}
            disabled={isLoading}
            className="gap-1.5 h-8 text-xs"
          >
            <RefreshCw className={cn('w-3.5 h-3.5', isLoading && 'animate-spin')} />
            {t.activity.refresh}
          </Button>
          <Button
            variant="outline"
            size="sm"
            disabled={filteredLogs.length === 0}
            onClick={handleExportJson}
            className="gap-1.5 h-8 text-xs"
          >
            <Download className="w-3.5 h-3.5" />
            JSON
          </Button>
          {logs.length > 0 && !confirmClear && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => setConfirmClear(true)}
              className="gap-1.5 h-8 text-xs"
            >
              <Trash2 className="w-3.5 h-3.5" />
              {t.activity.clear}
            </Button>
          )}
          {confirmClear && (
            <div className="flex items-center gap-1.5">
              <Button variant="destructive" size="sm" onClick={handleClear} className="h-8 text-xs">
                {t.activity.confirm}
              </Button>
              <Button variant="ghost" size="sm" onClick={() => setConfirmClear(false)} className="h-8 text-xs">
                {t.activity.cancel}
              </Button>
            </div>
          )}
        </div>
      </div>

      {/* Filters Bar */}
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <div className="inline-flex rounded-md border border-border bg-card overflow-hidden">
          {([
            { id: 'all', label: t.activity.filterAll },
            { id: 'profile', label: t.activity.filterProfiles },
            { id: 'proxy', label: t.activity.filterProxy },
            { id: 'cookies', label: t.activity.filterCookies },
            { id: 'error', label: t.activity.filterErrors },
          ] as Array<{ id: CategoryFilter; label: string }>).map((tab, idx) => (
            <button
              key={tab.id}
              type="button"
              onClick={() => setCategory(tab.id)}
              className={cn(
                'h-8 px-3 text-xs font-mono transition-colors cursor-pointer',
                idx > 0 && 'border-l border-border',
                category === tab.id
                  ? 'bg-accent text-foreground font-semibold'
                  : 'text-muted-foreground hover:text-foreground'
              )}
            >
              {tab.label}
            </button>
          ))}
        </div>

        <div className="relative flex-1 min-w-[200px] max-w-xs">
          <Search className="w-3.5 h-3.5 text-muted-foreground absolute left-3 top-1/2 -translate-y-1/2" />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t.activity.searchPlaceholder}
            className="w-full h-8 pl-8 pr-3 rounded-md border border-border bg-card text-xs font-mono text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-1 focus:ring-ring"
          />
        </div>
      </div>

      <div className="flex-1 overflow-y-auto space-y-2">
        {filteredLogs.length === 0 ? (
          <div className="py-16 text-center text-muted-foreground text-xs font-mono border border-border rounded-xl bg-card">
            {logs.length === 0
              ? t.activity.emptyNoLogs
              : t.activity.emptyNoMatch}
          </div>
        ) : (
          filteredLogs.map((item) => (
            <Card
              key={item.id}
              className="aether-activity-card p-3.5 flex items-start justify-between gap-4 border-border bg-card hover:border-primary/30"
            >
              <div className="flex items-start gap-3 min-w-0">
                <div className="mt-0.5 shrink-0">
                  {item.status === 'success' ? (
                    <CheckCircle2 className="w-4 h-4 text-emerald-500" />
                  ) : item.status === 'warn' ? (
                    <AlertTriangle className="w-4 h-4 text-amber-500" />
                  ) : (
                    <XCircle className="w-4 h-4 text-destructive" />
                  )}
                </div>
                <div className="flex flex-col min-w-0">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-xs font-semibold text-foreground">{item.action}</span>
                    {item.entityName && (
                      <Badge variant="secondary" className="text-[10px] font-mono">
                        {item.entityName}
                      </Badge>
                    )}
                    <span className="text-[10px] font-mono uppercase text-muted-foreground">
                      {item.entityType}
                    </span>
                  </div>
                  {item.details && (
                    <p className="text-[11.5px] text-muted-foreground font-mono mt-1 break-all">
                      {item.details}
                    </p>
                  )}
                </div>
              </div>

              <span className="text-[10.5px] font-mono text-muted-foreground shrink-0 tabular-nums">
                {formatLogTime(item.timestamp, language === 'pl' ? 'pl-PL' : 'en-US')}
              </span>
            </Card>
          ))
        )}
      </div>
    </div>
  );
};
