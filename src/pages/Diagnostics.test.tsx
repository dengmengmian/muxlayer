import { fireEvent, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { renderPage } from "@/components/test-utils";
import { Diagnostics } from "./Diagnostics";
import checksSource from "../../src-tauri/src/diagnostics/checks.rs?raw";
import { settingsData } from "@/lib/i18n/messages/settings-data";

vi.mock("@/lib/api");

const report = (name: string, status: string, message = "ok") => ({
  name,
  status,
  summary: "",
  created_at: "2026-06-16T00:00:00Z",
  checks: [{ id: "a", name: "Item", status, message }],
});

describe("Diagnostics", () => {
  beforeEach(() => vi.resetAllMocks());

  it("一键自检列出每一项，有问题的直接展开明细", async () => {
    vi.mocked(api.runFullSelfTest).mockResolvedValue({
      overall_status: "failed",
      summary: "",
      created_at: "",
      reports: [
        report("Health Check", "ok"),
        report("Codex Config Check", "failed", "wrong port"),
      ],
    } as never);
    renderPage(<Diagnostics />);
    fireEvent.click(screen.getByRole("button", { name: "全部检查" }));
    expect(await screen.findByText("wrong port")).toBeVisible();
    expect(screen.getAllByText("有问题").length).toBeGreaterThan(0);
    expect(screen.getAllByText("还没检查")).toHaveLength(5);
  });

  it("明细用中文说明是什么、怎么处理，并带上具体数值", async () => {
    vi.mocked(api.runCodexConfigCheck).mockResolvedValue({
      ...report("Codex Config Check", "warning"),
      checks: [
        {
          id: "model_provider",
          name: "model_provider",
          status: "warning",
          message: "Unexpected value: other",
          value: "other",
        },
      ],
    } as never);
    renderPage(<Diagnostics />);
    fireEvent.click(screen.getByRole("button", { name: "检查Codex 配置" }));
    expect(await screen.findByText(/当前选用的供应商/)).toBeVisible();
    expect(screen.getByText(/在「线路」页重新接入 Codex/)).toBeVisible();
    expect(screen.getByText(/other/)).toBeVisible();
    expect(screen.queryByText(/Unexpected value/)).toBeNull();
  });

  it("后端的每个检查项都有说明", () => {
    const ids = [
      ...checksSource
        .split("#[cfg(test)]")[0]
        .matchAll(/CheckItem::(\w+)\(\s*"(\w+)"/g),
    ];
    expect(ids.length).toBeGreaterThan(30);
    for (const [, status, id] of ids) {
      expect(settingsData).toHaveProperty([`diag.item.${id}`]);
      if (status !== "ok") {
        expect(settingsData).toHaveProperty([`diag.fix.${id}`]);
      }
    }
  });

  it("可以只查一项，查不成时显示原因", async () => {
    vi.mocked(api.runProviderCheck).mockRejectedValue({ message: "数据库忙" });
    renderPage(<Diagnostics />);
    fireEvent.click(screen.getByRole("button", { name: "检查供应商" }));
    expect(await screen.findByText("没检查成：数据库忙")).toBeVisible();
    expect(api.runFullSelfTest).not.toHaveBeenCalled();
  });

  it("导出成功但有内容缺失时也要说出来", async () => {
    vi.mocked(api.exportDiagnosticBundle).mockResolvedValue({
      success: true,
      path: "/tmp/diag",
      files: ["a"],
      warnings: ["请求记录没放进去"],
    });
    renderPage(<Diagnostics />);
    fireEvent.click(screen.getByRole("button", { name: "导出诊断包" }));
    expect(await screen.findByText("请求记录没放进去")).toBeVisible();
    expect(screen.getByText(/\/tmp\/diag/)).toBeVisible();
    expect(api.exportDiagnosticBundle).toHaveBeenCalledWith(true, 50);
  });

  it("导出失败不显示成功", async () => {
    vi.mocked(api.exportDiagnosticBundle).mockRejectedValue({
      message: "磁盘满了",
    });
    renderPage(<Diagnostics />);
    fireEvent.click(screen.getByRole("button", { name: "导出诊断包" }));
    expect(await screen.findByText("没导出来：磁盘满了")).toBeVisible();
  });
});
