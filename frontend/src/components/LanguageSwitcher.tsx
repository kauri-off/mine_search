import { Menu, MenuButton, MenuItem, MenuItems } from "@headlessui/react";
import { ChevronDown } from "lucide-react";
import { useTranslation } from "@/i18n";
import type { Language } from "@/i18n";
import { cn } from "@/cn";

const FlagGB = () => (
  <svg viewBox="0 0 60 30" className="w-4 h-[11px] rounded-[1px] shrink-0" aria-hidden="true">
    <rect width="60" height="30" fill="#012169" />
    <path d="M0 0l60 30M60 0L0 30" stroke="#fff" strokeWidth="6" />
    <path d="M0 0l60 30M60 0L0 30" stroke="#C8102E" strokeWidth="2" />
    <path d="M30 0v30M0 15h60" stroke="#fff" strokeWidth="10" />
    <path d="M30 0v30M0 15h60" stroke="#C8102E" strokeWidth="6" />
  </svg>
);

const FlagRU = () => (
  <svg viewBox="0 0 3 2" className="w-4 h-[11px] rounded-[1px] shrink-0" aria-hidden="true">
    <rect width="3" height="2" fill="#fff" />
    <rect y="0.667" width="3" height="0.667" fill="#0039A6" />
    <rect y="1.333" width="3" height="0.667" fill="#D52B1E" />
  </svg>
);

const LANGUAGES: { code: Language; label: string; Flag: () => React.JSX.Element }[] = [
  { code: "en", label: "English", Flag: FlagGB },
  { code: "ru", label: "Русский", Flag: FlagRU },
];

export const LanguageSwitcher = () => {
  const { lang, setLang } = useTranslation();
  const current = LANGUAGES.find((l) => l.code === lang) ?? LANGUAGES[0];

  return (
    <Menu as="div" className="relative">
      <MenuButton className="group flex items-center gap-2 w-full px-3 py-2 rounded-lg hover:bg-white/5 text-slate-400 hover:text-slate-200 text-sm">
        <current.Flag />
        <span>{current.label}</span>
        <ChevronDown className="w-3.5 h-3.5 ml-auto transition-transform duration-150 ease-out group-data-open:rotate-180 motion-reduce:transition-none" />
      </MenuButton>
      <MenuItems
        transition
        className="menu-panel absolute bottom-full left-0 mb-1 w-full rounded-lg bg-surface border border-border shadow-xl z-50 focus:outline-none"
      >
        {LANGUAGES.map(({ code, label, Flag }) => (
          <MenuItem key={code}>
            <button
              type="button"
              onClick={() => setLang(code)}
              className={cn(
                "flex items-center gap-2 w-full px-3 py-2 text-sm rounded-lg data-focus:bg-white/5",
                lang === code ? "text-indigo-300" : "text-slate-400",
              )}
            >
              <Flag />
              <span>{label}</span>
            </button>
          </MenuItem>
        ))}
      </MenuItems>
    </Menu>
  );
};
