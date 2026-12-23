import type { Metadata } from "next";

import "./globals.css";
import "./components/sites.css";

export const metadata: Metadata = {
  title: "s10 console",
  description: "Admin + user console for the s10 analytics substrate.",
};

export const dynamic = "force-dynamic";

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <head>{process.env.S10_AUTH_MODE !== "local" && <>
        <link rel="preconnect" href="https://fonts.googleapis.com" />
        <link rel="preconnect" href="https://fonts.gstatic.com" crossOrigin="anonymous" />
        <link
          href="https://fonts.googleapis.com/css2?family=Source+Serif+4:opsz,wght@8..60,400;8..60,600;8..60,700&display=swap"
          rel="stylesheet"
        />
      </>}</head>
      <body>{children}</body>
    </html>
  );
}
