import { lazy, Suspense } from "react";
import { BrowserRouter, Link, Routes, Route, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Toaster } from "sonner";
import { LanguageProvider, useTranslation } from "./i18n";
import { Login } from "./pages/Login";
import { ProtectedRoute } from "./components/ProtectedRoute";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { AppShell } from "./components/AppShell";
import { Spinner } from "./components";

const Dashboard = lazy(() => import("./pages/Dashboard").then((m) => ({ default: m.Dashboard })));
const ServerDetail = lazy(() => import("./pages/ServerDetail").then((m) => ({ default: m.ServerDetail })));
const Stats = lazy(() => import("./pages/Stats").then((m) => ({ default: m.Stats })));
const Players = lazy(() => import("./pages/Players").then((m) => ({ default: m.Players })));
const Workers = lazy(() => import("./pages/Workers").then((m) => ({ default: m.Workers })));
const Advanced = lazy(() => import("./pages/Advanced").then((m) => ({ default: m.Advanced })));

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      refetchOnWindowFocus: false,
      retry: 1,
    },
  },
});

const PageFallback = () => (
  <div className="flex-1 flex items-center justify-center">
    <Spinner className="w-8 h-8" />
  </div>
);

const NotFound = () => {
  const { t } = useTranslation();
  return (
    <div className="flex-1 flex flex-col items-center justify-center gap-3 p-4 text-center">
      <p className="text-slate-300">{t.common.pageNotFound}</p>
      <Link to="/" className="press text-sm text-indigo-400 hover:text-indigo-300">
        {t.common.goToDashboard}
      </Link>
    </div>
  );
};

const ShellRoutes = () => {
  const { pathname } = useLocation();
  return (
    <AppShell>
      <ErrorBoundary resetKey={pathname}>
        <Suspense fallback={<PageFallback />}>
          <Routes>
            <Route path="/" element={<Dashboard />} />
            <Route path="/server/:serverId" element={<ServerDetail />} />
            <Route path="/stats" element={<Stats />} />
            <Route path="/players" element={<Players />} />
            <Route path="/workers" element={<Workers />} />
            <Route path="/advanced" element={<Advanced />} />
            <Route path="*" element={<NotFound />} />
          </Routes>
        </Suspense>
      </ErrorBoundary>
    </AppShell>
  );
};

function App() {
  return (
    <LanguageProvider>
      <QueryClientProvider client={queryClient}>
        <BrowserRouter>
          <div className="min-h-dvh bg-app text-slate-100 font-sans">
            <ErrorBoundary>
              <Routes>
                <Route path="/login" element={<Login />} />
                <Route
                  path="/*"
                  element={
                    <ProtectedRoute>
                      <ShellRoutes />
                    </ProtectedRoute>
                  }
                />
              </Routes>
            </ErrorBoundary>
            <Toaster
              theme="dark"
              position="bottom-right"
              toastOptions={{
                style: {
                  background: "var(--color-surface)",
                  border: "1px solid var(--color-border)",
                  color: "var(--color-slate-200)",
                },
              }}
            />
          </div>
        </BrowserRouter>
      </QueryClientProvider>
    </LanguageProvider>
  );
}

export default App;
