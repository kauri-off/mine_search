import { useCallback, useEffect, useState } from "react";
import { NavLink } from "react-router-dom";
import { useMutation } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { toast } from "sonner";
import { LayoutDashboard, BarChart3, Users, Cpu, Menu, X, RefreshCw, LogOut, Search, Keyboard } from "lucide-react";
import { cn } from "@/cn";
import { errorCode, logout, systemApi } from "@/api/client";
import { LanguageSwitcher } from "./LanguageSwitcher";
import { Drawer } from "./Drawer";
import { ConfirmDialog } from "./ConfirmDialog";
import { CommandPalette } from "./CommandPalette";
import { ShortcutsHelp } from "./ShortcutsHelp";
import { Kbd, Wordmark } from "@/components";
import { useTranslation } from "@/i18n";
import { useGlobalShortcuts } from "@/hooks/useGlobalShortcuts";

const RESTART_CODES = new Set([Code.Unavailable, Code.Unknown, Code.Canceled, Code.DeadlineExceeded, Code.Aborted]);
const RESTART_POLL_MS = 2_000;
const RESTART_DEADLINE_MS = 60_000;

const navLinkClass = ({ isActive }: { isActive: boolean }) =>
  cn(
    "flex items-center gap-3 px-3 py-2 rounded-lg text-sm font-medium border transition-colors duration-150",
    isActive
      ? "bg-indigo-600/20 text-indigo-300 border-indigo-600/30"
      : "text-slate-400 border-transparent hover:text-slate-200 hover:bg-white/5",
  );

interface SidebarProps {
  onClose?: () => void;
  onSearch: () => void;
  onHelp: () => void;
  onRequestUpdate: () => void;
  updateBusy: boolean;
  updateStarted: boolean;
  waitingRestart: boolean;
}

const Sidebar = ({ onClose, onSearch, onHelp, onRequestUpdate, updateBusy, updateStarted, waitingRestart }: SidebarProps) => {
  const { t } = useTranslation();
  const links = [
    { to: "/", label: t.dashboard.title, icon: LayoutDashboard },
    { to: "/stats", label: t.stats.title, icon: BarChart3 },
    { to: "/players", label: t.players.title, icon: Users },
    { to: "/workers", label: t.workers.title, icon: Cpu },
  ];

  return (
    <>
      <div className="px-5 py-5 border-b border-border flex items-center justify-between">
        <Wordmark className="text-lg" />
        {onClose && (
          <button type="button" onClick={onClose} aria-label={t.common.close} className="p-1 text-slate-400 hover:text-slate-200">
            <X className="w-5 h-5" />
          </button>
        )}
      </div>

      <div className="px-3 pt-3">
        <button
          type="button"
          onClick={onSearch}
          className="w-full flex items-center gap-2 px-3 py-2 rounded-lg text-sm bg-surface border border-border text-faint hover:text-slate-300 hover:border-border-hover"
        >
          <Search className="w-3.5 h-3.5 shrink-0" />
          <span className="truncate">{t.toolbar.search}</span>
          <span className="ml-auto hidden md:flex gap-0.5">
            <Kbd>Ctrl</Kbd>
            <Kbd>K</Kbd>
          </span>
        </button>
      </div>

      <nav className="flex-1 px-3 py-4 space-y-1 overflow-y-auto">
        {links.map(({ to, label, icon: Icon }) => (
          <NavLink key={to} to={to} end={to === "/"} className={navLinkClass} onClick={onClose}>
            <Icon className="w-4 h-4 shrink-0" />
            {label}
          </NavLink>
        ))}
      </nav>

      <div className="px-3 py-4 border-t border-border space-y-2 pb-[max(1rem,env(safe-area-inset-bottom))]">
        <button
          type="button"
          onClick={onRequestUpdate}
          disabled={updateBusy}
          className="w-full flex items-center justify-center gap-2 px-3 py-2 rounded-lg text-sm font-medium bg-indigo-600/20 border border-indigo-600/40 text-indigo-300 hover:bg-indigo-600/30 disabled:opacity-50 disabled:cursor-not-allowed"
        >
          <RefreshCw className={cn("w-4 h-4 shrink-0", updateBusy && "animate-spin")} />
          {updateBusy ? t.system.updating : t.system.updateStack}
        </button>
        {updateStarted && (
          <p role="status" className="enter text-xs text-green-400 text-center">
            {t.system.updateStarted}
          </p>
        )}
        {waitingRestart && (
          <p role="status" className="enter text-xs text-amber-400 text-center">
            {t.system.updateWaiting}
          </p>
        )}
        <LanguageSwitcher />
        <div className="flex gap-1">
          <button
            type="button"
            onClick={onHelp}
            title={t.shortcuts.open}
            aria-label={t.shortcuts.open}
            className="hidden md:flex p-2 rounded-lg text-slate-400 hover:text-slate-200 hover:bg-white/5"
          >
            <Keyboard className="w-4 h-4" />
          </button>
          <button
            type="button"
            onClick={logout}
            className="flex-1 flex items-center gap-2 px-3 py-2 rounded-lg text-sm text-slate-400 hover:text-slate-200 hover:bg-white/5"
          >
            <LogOut className="w-4 h-4 shrink-0" />
            {t.session.logout}
          </button>
        </div>
      </div>
    </>
  );
};

export const AppShell = ({ children }: { children: React.ReactNode }) => {
  const { t } = useTranslation();
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const [waitingRestart, setWaitingRestart] = useState(false);
  const [confirmUpdate, setConfirmUpdate] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);

  const togglePalette = useCallback(() => setPaletteOpen((o) => !o), []);
  const openHelp = useCallback(() => setHelpOpen(true), []);
  useGlobalShortcuts(togglePalette, openHelp);

  const update = useMutation({ mutationFn: systemApi.triggerUpdate });

  useEffect(() => {
    if (!waitingRestart) return;
    let active = true;
    let nextPoll = setTimeout(poll, RESTART_POLL_MS);
    const deadline = setTimeout(() => {
      active = false;
      clearTimeout(nextPoll);
      setWaitingRestart(false);
      toast.error(t.system.updateUnknown);
    }, RESTART_DEADLINE_MS);

    async function poll() {
      try {
        await systemApi.ping();
      } catch {
        if (active) nextPoll = setTimeout(poll, RESTART_POLL_MS);
        return;
      }
      if (active) {
        active = false;
        clearTimeout(deadline);
        window.location.reload();
      }
    }

    return () => {
      active = false;
      clearTimeout(deadline);
      clearTimeout(nextPoll);
    };
  }, [waitingRestart, t.system.updateUnknown]);

  const sidebarProps = {
    onSearch: () => {
      setSidebarOpen(false);
      setPaletteOpen(true);
    },
    onHelp: openHelp,
    onRequestUpdate: () => setConfirmUpdate(true),
    updateBusy: update.isPending || waitingRestart,
    updateStarted: update.isSuccess,
    waitingRestart,
  };

  return (
    <div className="flex h-dvh flex-col md:flex-row">
      <header className="flex md:hidden items-center gap-3 px-4 box-content h-12 pt-[env(safe-area-inset-top)] bg-panel border-b border-border shrink-0">
        <button type="button" onClick={() => setSidebarOpen(true)} aria-label={t.common.menu} className="p-1 text-slate-400 hover:text-slate-200">
          <Menu className="w-5 h-5" />
        </button>
        <Wordmark className="text-base" />
        <button type="button" onClick={togglePalette} aria-label={t.toolbar.search} className="ml-auto p-1 text-slate-400 hover:text-slate-200">
          <Search className="w-5 h-5" />
        </button>
      </header>

      <aside className="hidden md:flex w-56 shrink-0 bg-panel border-r border-border flex-col">
        <Sidebar {...sidebarProps} />
      </aside>

      <Drawer isOpen={sidebarOpen} onClose={() => setSidebarOpen(false)} label={t.dashboard.title}>
        <div className="w-56 bg-panel border-r border-border flex flex-col h-dvh">
          <Sidebar {...sidebarProps} onClose={() => setSidebarOpen(false)} />
        </div>
      </Drawer>

      <main className="flex-1 overflow-hidden flex flex-col min-w-0">{children}</main>

      <ConfirmDialog
        isOpen={confirmUpdate}
        title={t.system.updateConfirm}
        onClose={() => setConfirmUpdate(false)}
        onConfirm={() => update.mutate(undefined, {
          onError: (error) => {
            const code = errorCode(error);
            if (code !== null && RESTART_CODES.has(code)) {
              setWaitingRestart(true);
            } else {
              toast.error(t.session.updateError);
            }
          },
        })}
      />
      {paletteOpen && <CommandPalette onClose={() => setPaletteOpen(false)} onShowHelp={openHelp} />}
      <ShortcutsHelp isOpen={helpOpen} onClose={() => setHelpOpen(false)} />
    </div>
  );
};
