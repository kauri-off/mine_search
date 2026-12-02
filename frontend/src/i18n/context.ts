import { createContext, useContext } from "react";
import type { Translations } from "./translations";
import { en } from "./en";
import { ru } from "./ru";

export type Language = "en" | "ru";

const STORAGE_KEY = "lang";

export const TRANSLATIONS: Record<Language, Translations> = { en, ru };

// See docs/adr/0005-browser-deployment-and-protocol-adapter.md#adapt-generated-types-at-the-browser-api-boundary
export function detectLanguage(): Language {
  const isLanguage = (v: string | null): v is Language =>
    v !== null && Object.hasOwn(TRANSLATIONS, v);

  let saved: string | null;
  try {
    saved = localStorage.getItem(STORAGE_KEY);
  } catch {
    saved = null;
  }
  if (isLanguage(saved)) return saved;

  const browserLang = navigator.language.split("-")[0];
  return isLanguage(browserLang) ? browserLang : "en";
}

export function storeLanguage(lang: Language) {
  try {
    localStorage.setItem(STORAGE_KEY, lang);
  } catch {
    return;
  }
}

export interface LanguageContextValue {
  lang: Language;
  setLang: (lang: Language) => void;
  t: Translations;
}

export const LanguageContext = createContext<LanguageContextValue | null>(null);

export const useTranslation = () => {
  const ctx = useContext(LanguageContext);
  if (!ctx)
    throw new Error("useTranslation must be used within LanguageProvider");
  return ctx;
};
