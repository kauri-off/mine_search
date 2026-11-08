import { useId, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { Lock } from "lucide-react";
import { ConnectError, Code } from "@connectrpc/connect";
import { authApi, safeNextPath } from "@/api/client";
import { Spinner, Wordmark } from "@/components";
import { useTranslation } from "@/i18n";

export const Login = () => {
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [isPending, setIsPending] = useState(false);
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const inputId = useId();

  const handleLogin = async (e: React.FormEvent) => {
    e.preventDefault();
    setError("");
    setIsPending(true);
    try {
      await authApi.login({ password });
      navigate(safeNextPath(params.get("next")), { replace: true });
    } catch (err) {
      if (err instanceof ConnectError && err.code === Code.Unauthenticated) {
        setError(t.login.wrongPassword);
      } else if (err instanceof ConnectError && err.code === Code.ResourceExhausted) {
        setError(t.login.tooManyRequests);
      } else {
        setError(t.login.networkError);
      }
    } finally {
      setIsPending(false);
    }
  };

  return (
    <div className="flex min-h-dvh items-center justify-center bg-app px-4">
      <div className="w-full max-w-sm">
        <div className="text-center mb-8">
          <Wordmark className="text-2xl" />
        </div>

        <form onSubmit={handleLogin} className="bg-panel border border-border rounded-2xl p-6 sm:p-8 shadow-2xl shadow-black/40">
          {error && (
            <div role="alert" className="enter mb-4 px-3 py-2 bg-red-950/40 border border-red-800/40 text-red-400 text-sm rounded-lg text-center">
              {error}
            </div>
          )}

          <div className="mb-5">
            <label htmlFor={inputId} className="block mb-1.5 text-xs font-medium text-slate-400">
              {t.login.token}
            </label>
            <div className="relative">
              <Lock className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-faint" aria-hidden="true" />
              <input
                id={inputId}
                type="password"
                autoFocus
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="w-full pl-10 pr-4 py-2.5 bg-surface border border-border rounded-lg text-sm text-slate-200 focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors"
              />
            </div>
          </div>

          <button
            type="submit"
            disabled={isPending || !password}
            className="w-full flex items-center justify-center py-2.5 rounded-lg text-sm font-semibold bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {isPending ? <Spinner className="w-5 h-5 text-white" /> : t.login.login}
          </button>
        </form>
      </div>
    </div>
  );
};
