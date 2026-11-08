import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { errorCode, getToken, serverApi } from "@/api/client";
import { ErrorState, Spinner } from "@/components";
import { useTranslation } from "@/i18n";

interface ProtectedRouteProps {
  children: React.ReactNode;
}

export const ProtectedRoute = ({ children }: ProtectedRouteProps) => {
  const { t } = useTranslation();
  const { isLoading, isError, error, refetch } = useQuery({
    queryKey: ["auth"],
    queryFn: serverApi.fetchMe,
    staleTime: Infinity,
    retry: false,
  });

  useEffect(() => {
    const onStorage = () => {
      if (!getToken()) window.location.href = "/login";
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  if (isLoading) {
    return (
      <div className="min-h-dvh flex items-center justify-center">
        <Spinner className="w-10 h-10" />
      </div>
    );
  }

  if (isError) {
    if (errorCode(error) === Code.Unauthenticated) return null;
    return (
      <div className="min-h-dvh flex items-center justify-center p-4">
        <ErrorState message={t.common.backendUnreachable} onRetry={() => refetch()} />
      </div>
    );
  }

  return <>{children}</>;
};
