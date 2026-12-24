import type { Metadata, Viewport } from "next";
import { cookies } from "next/headers";

import "./globals.css";
import "./components/sites.css";

export const metadata: Metadata = {
  title: "s10 console",
  description: "Every signal from every site, and what needs you now.",
};
export const viewport: Viewport = { colorScheme: "light dark" };

export const dynamic = "force-dynamic";

/** The server reads the chosen theme from a cookie, so the first paint and the
 *  first client render agree. With no cookie, CSS follows the device. */
export default async function RootLayout({ children }: { children: React.ReactNode }) {
  const chosen = (await cookies()).get("s10_theme")?.value;
  return (
    <html lang="en" data-theme={chosen === "light" || chosen === "dark" ? chosen : undefined}>
      <body>{children}</body>
    </html>
  );
}
