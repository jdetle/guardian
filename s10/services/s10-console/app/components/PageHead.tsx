/* The top of every screen: its name, one plain sentence, and how the numbers
   are made for a person who wants to check them. */
import type { ReactNode } from "react";

export function PageHead({
  title,
  children,
  how,
  side,
}: {
  title: ReactNode;
  children?: ReactNode;
  how?: ReactNode;
  side?: ReactNode;
}) {
  return (
    <header className="page-head">
      <div>
        <h1 className="page-h1">{title}</h1>
        {children ? <p className="page-lede">{children}</p> : null}
        {how ? (
          <details className="how">
            <summary>How this is measured</summary>
            <p>{how}</p>
          </details>
        ) : null}
      </div>
      {side ? <div className="page-head-side">{side}</div> : null}
    </header>
  );
}
