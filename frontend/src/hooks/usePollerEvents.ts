import { useEffect } from "react";
import { EventsOn, EventsOff } from "../../wailsjs/runtime/runtime";
import { dlog } from "@/lib/debugLog";

/**
 * Listens for backend debug log events.
 * The background poller has been removed; this hook now only forwards
 * debug:log events from the Go backend to the frontend debug panel.
 */
export function usePollerEvents() {
  useEffect(() => {
    const handleDebugLog = (entry: { tag: string; detail: string }) => {
      dlog(entry.tag, entry.detail);
    };

    EventsOn("debug:log", handleDebugLog);
    return () => {
      EventsOff("debug:log");
    };
  }, []);
}
