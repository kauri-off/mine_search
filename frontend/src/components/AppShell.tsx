import { useCallback, useState } from "react";
import { NavLink, useLocation } from "react-router-dom";
import { LayoutDashboard, BarChart3, Users, Cpu, FlaskConical, Menu, X, ExternalLink, LogOut, Search, Keyboard } from "lucide-react";
import { cn } from "@/cn";
import { logout } from "@/api/client";
import { LanguageSwitcher } from "./LanguageSwitcher";
import { Drawer } from "./Drawer";
import { CommandPalette } from "./CommandPalette";
import { ShortcutsHelp } from "./ShortcutsHelp";
import { Kbd, Wordmark } from "@/components";
import { useTranslation } from "@/i18n";
import { useGlobalShortcuts } from "@/hooks/useGlobalShortcuts";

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
}

const Sidebar = ({ onClose, onSearch, onHelp }: SidebarProps) => {
  const { t } = useTranslation();
  const { pathname, search, hash, state } = useLocation();
  const preserveDashboardLocation = pathname === "/" && state != null;
  const links = [
    { to: "/", label: t.dashboard.title, icon: LayoutDashboard },
    { to: "/stats", label: t.stats.title, icon: BarChart3 },
    { to: "/players", label: t.players.title, icon: Users },
    { to: "/workers", label: t.workers.title, icon: Cpu },
    { to: "/advanced", label: t.advanced.title, icon: FlaskConical },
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
          <NavLink
            key={to}
            to={to === "/" && preserveDashboardLocation ? { pathname, search, hash } : to}
            end={to === "/"}
            state={to === "/" && preserveDashboardLocation ? state : undefined}
            className={navLinkClass}
            onClick={onClose}
          >
            <Icon className="w-4 h-4 shrink-0" />
            {label}
          </NavLink>
        ))}
      </nav>

      <div className="px-3 py-4 border-t border-border space-y-2 pb-[max(1rem,env(safe-area-inset-bottom))]">
        <a
          href="https://github.com/kauri-off/mine_search#updates-and-maintenance"
          target="_blank"
          rel="noopener noreferrer"
          className="flex items-center gap-2 px-3 py-2 rounded-lg text-sm text-slate-400 hover:text-slate-200 hover:bg-white/5"
        >
          <ExternalLink className="w-4 h-4 shrink-0" />
          {t.system.updateInstructions}
        </a>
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
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);

  const togglePalette = useCallback(() => setPaletteOpen((o) => !o), []);
  const openHelp = useCallback(() => setHelpOpen(true), []);
  useGlobalShortcuts(togglePalette, openHelp);

  const sidebarProps = {
    onSearch: () => {
      setSidebarOpen(false);
      setPaletteOpen(true);
    },
    onHelp: openHelp,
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

      {paletteOpen && <CommandPalette onClose={() => setPaletteOpen(false)} onShowHelp={openHelp} />}
      <ShortcutsHelp isOpen={helpOpen} onClose={() => setHelpOpen(false)} />
    </div>
  );
};
