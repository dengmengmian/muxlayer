import { Button } from "@/components/ui";
import { useI18n } from "@/lib/i18n";

export const PAGE_SIZE = 50;
export function pageStart(total: number, page: number) {
  const last = Math.max(1, Math.ceil(total / PAGE_SIZE));
  return (Math.min(page, last) - 1) * PAGE_SIZE;
}

export function pageItems<T>(rows: readonly T[], page: number) {
  const start = pageStart(rows.length, page);
  return rows.slice(start, start + PAGE_SIZE);
}

export function NetworkPager({
  page,
  total,
  onChange: goToPage,
}: {
  page: number;
  total: number;
  onChange: (page: number) => void;
}) {
  const { t } = useI18n();
  const pageCount = Math.ceil(total / PAGE_SIZE);
  if (pageCount <= 1) return null;
  const currentPage = Math.min(page, pageCount);
  const pageNumbers = Array.from({ length: pageCount }, (_, i) => i + 1).filter(
    (n) =>
      pageCount <= 7 ||
      n === 1 ||
      n === pageCount ||
      Math.abs(n - currentPage) <= 1
  );
  return (
    <nav
      aria-label={t("net.connections.pages")}
      className="flex shrink-0 flex-wrap items-center justify-center gap-1"
    >
      <Button
        disabled={currentPage === 1}
        onClick={() => goToPage(currentPage - 1)}
      >
        {t("net.connections.prev")}
      </Button>
      {pageNumbers.map((n, i) => (
        <span key={n} className="inline-flex items-center gap-1">
          {i > 0 && n - pageNumbers[i - 1] > 1 && (
            <span className="px-1 text-text-muted">…</span>
          )}
          <Button
            className="min-w-8 tabular-nums"
            kind={n === currentPage ? "primary" : "ghost"}
            aria-current={n === currentPage ? "page" : undefined}
            onClick={() => goToPage(n)}
          >
            {n}
          </Button>
        </span>
      ))}
      <Button
        disabled={currentPage === pageCount}
        onClick={() => goToPage(currentPage + 1)}
      >
        {t("net.connections.next")}
      </Button>
    </nav>
  );
}
