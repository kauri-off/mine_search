import { LoaderEvidence } from "@/gen/worker_pb";
import type { ServerInfoResponse } from "@/types";

export function loaderHint({ loader_evidence, requires_mods }: ServerInfoResponse) {
  switch (loader_evidence) {
    case LoaderEvidence.ADVERTISED:
      return "loaderAdvertised";
    case LoaderEvidence.VERSION_NAME:
      return "loaderName";
    case LoaderEvidence.NONE:
      return "loaderNone";
    default:
      return requires_mods ? "loaderLegacy" : "loaderNone";
  }
}
