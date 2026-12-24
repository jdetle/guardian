/* A moment, as "3m ago" or as the time on the clock. The server and the browser
   read their own clock and time zone, so the text can differ by a little. React
   is told to expect that here, on this one text node, and nowhere else. */
"use client";

import { absTime, relTime } from "@/lib/enums";

export function Ago({ ms, clock }: { ms: number; clock?: boolean }) {
  return (
    <time dateTime={new Date(ms).toISOString()} title={absTime(ms)} suppressHydrationWarning>
      {clock ? absTime(ms) : relTime(ms)}
    </time>
  );
}
