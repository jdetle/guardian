/* One way to write an amount. A client component may import this file. */
export function money(n: number | null, currency = "USD"): string {
  if (n === null) return "unknown";
  return new Intl.NumberFormat("en-US", { style: "currency", currency, maximumFractionDigits: Math.abs(n) >= 10 ? 0 : 2 }).format(n);
}
