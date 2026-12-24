/* What stands around both ways to sign in. */
import type { ReactNode } from "react";

export function LoginFrame({ children }: { children: ReactNode }) {
  return (
    <main className="login-wrap">
      <div className="login-card">
        <span className="rail-mark" aria-hidden>s10</span>
        <h1>s10 console</h1>
        <p>Every signal from every site, and what needs you now.</p>
        {children}
      </div>
    </main>
  );
}
