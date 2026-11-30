import { describe, expect, it } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { RenderIrView } from "./RenderIrView";
import { computeSandboxAttribute, isAllowedKovaPreviewUrl } from "./SafeHtmlView";
import type { RenderIr } from "../types/protocol";

describe("Universal Render IR v1 (all 10 primitives)", () => {
  const sampleIrs: Array<[string, RenderIr, string]> = [
    [
      "codeText",
      {
        kind: "codeText",
        content: "fn main() {\n  println!(\"hello\");\n}",
        language: "rust",
        filePath: "src/main.rs",
        startLine: 1,
        totalLines: 3,
        truncated: false,
      },
      "ir-code-text",
    ],
    [
      "markdown",
      {
        kind: "markdown",
        title: "README.md",
        content: "# Architecture\n\n- [x] Microkernel\n\n$E = mc^2$",
        toc: [{ level: 1, title: "Architecture", anchor: "architecture" }],
      },
      "ir-markdown",
    ],
    [
      "dataTable",
      {
        kind: "dataTable",
        title: "Query Rows",
        page: {
          columns: [
            { name: "id", dataType: "int", nullable: false },
            { name: "name", dataType: "text", nullable: true },
          ],
          rows: [
            [1, "alpha"],
            [2, "beta"],
          ],
          nextCursor: "200",
          totalHint: 500,
          truncated: true,
        },
        sortable: true,
        filterable: true,
      },
      "ir-data-table",
    ],
    [
      "chartSpec",
      {
        kind: "chartSpec",
        title: "Latency p95",
        chartType: "line",
        xLabel: "time",
        yLabel: "ms",
        series: [{ name: "p95", points: [["12:00", 12.5], ["12:05", 18.2]] }],
      },
      "ir-chart-spec",
    ],
    [
      "treeJson",
      {
        kind: "treeJson",
        title: "OpenAPI Spec",
        root: { openapi: "3.0.3", info: { title: "Billing" } },
      },
      "ir-tree-json",
    ],
    [
      "diffView",
      {
        kind: "diffView",
        title: "DOCX Diff",
        mode: "structured",
        leftLabel: "rev1:spec.docx",
        rightLabel: "rev2:spec.docx",
        hunks: [
          {
            oldStart: 1,
            oldLines: 2,
            newStart: 1,
            newLines: 2,
            lines: ["-old line", "+new line"],
          },
        ],
        structuredChanges: [
          { path: "block[1]", change: "modified", before: "v1", after: "v2" },
        ],
      },
      "ir-diff-view",
    ],
    [
      "safeHtml",
      {
        kind: "safeHtml",
        title: "report.html",
        previewUrl:
          "http://127.0.0.1:43210/workspace/ws-1/report.html?token=0123456789abcdef0123456789abcdef",
        mime: "text/html; charset=utf-8",
        sandboxFlags: ["allow-scripts", "allow-same-origin"],
      },
      "ir-safe-html",
    ],
    [
      "testReport",
      {
        kind: "testReport",
        report: {
          runId: "run-1",
          checkId: "unit-tests",
          scope: { kind: "global" },
          passed: 9,
          failed: 1,
          skipped: 0,
          durationMs: 320,
          cases: [
            {
              id: "c1",
              name: "handles prod lock",
              status: "failed",
              durationMs: 12,
              filePath: "src/gate.rs",
              line: 88,
              message: "assertion failed",
            },
          ],
          artifacts: [],
          createdAt: 1700000000000,
        },
      },
      "ir-test-report",
    ],
    [
      "topologyGraph",
      {
        kind: "topologyGraph",
        title: "Service DAG",
        nodes: [
          { id: "pg", label: "postgres", kind: "docker", status: "running" },
          { id: "api", label: "api-server", kind: "native", status: "starting" },
        ],
        edges: [{ from: "pg", to: "api", label: "ready", status: "declared" }],
      },
      "ir-topology-graph",
    ],
    [
      "artifactList",
      {
        kind: "artifactList",
        title: "Outputs",
        artifacts: [
          {
            id: "art-1",
            scope: { kind: "global" },
            kind: "query-export",
            mime: "text/csv",
            path: "/tmp/export.csv",
            sizeBytes: 4096,
            producerOpId: "qex-1",
            createdAt: 1700000000000,
            metadata: {},
          },
        ],
      },
      "ir-artifact-list",
    ],
  ];

  it.each(sampleIrs)("renders %s primitive", (_name, ir, testId) => {
    const { unmount } = render(<RenderIrView ir={ir} />);
    expect(screen.getByTestId(testId)).toBeTruthy();
    unmount();
  });

  it("enforces SafeHtml sandbox security invariants", () => {
    // Only loopback 127.0.0.1 signed preview bridge URLs are allowed
    expect(
      isAllowedKovaPreviewUrl(
        "http://127.0.0.1:50001/artifacts/art-1?token=abcdef0123456789abcdef0123456789",
      ),
    ).toBe(true);
    expect(
      isAllowedKovaPreviewUrl(
        "http://127.0.0.1:50001/preview/abcdef0123456789abcdef0123456789/index.html",
      ),
    ).toBe(true);
    expect(isAllowedKovaPreviewUrl("https://evil.example.com/report.html?token=abc")).toBe(false);
    expect(isAllowedKovaPreviewUrl("javascript:alert(1)")).toBe(false);
    expect(isAllowedKovaPreviewUrl("http://127.0.0.1:50001/artifacts/art-1")).toBe(false);

    // Static safe mode strictly blocks scripts; interactive mode NEVER grants allow-same-origin
    expect(computeSandboxAttribute(false, ["allow-scripts", "allow-same-origin"])).toBe("");
    const interactiveSandbox = computeSandboxAttribute(true, [
      "allow-scripts",
      "allow-same-origin",
      "allow-top-navigation",
    ]);
    expect(interactiveSandbox).toContain("allow-scripts");
    expect(interactiveSandbox).not.toContain("allow-same-origin");
    expect(interactiveSandbox).not.toContain("allow-top-navigation");

    // Verify rendered iframe defaults to sandbox="" and requires explicit confirmation to enable scripts
    const { container } = render(
      <RenderIrView
        ir={{
          kind: "safeHtml",
          title: "xss-check.html",
          previewUrl:
            "http://127.0.0.1:43210/workspace/ws-1/xss.html?token=0123456789abcdef0123456789abcdef",
          mime: "text/html; charset=utf-8",
          sandboxFlags: ["allow-scripts", "allow-same-origin"],
        }}
      />,
    );
    const iframe = container.querySelector("iframe");
    expect(iframe).toBeTruthy();
    expect(iframe?.getAttribute("sandbox")).toBe("");

    fireEvent.click(screen.getByTestId("safehtml-enable-interactive-btn"));
    expect(screen.getByTestId("safehtml-confirm-banner")).toBeTruthy();
    fireEvent.click(screen.getByTestId("safehtml-confirm-interactive-btn"));
    const updatedIframe = container.querySelector("iframe");
    expect(updatedIframe?.getAttribute("sandbox")).toBe("allow-scripts");
  });

  it("blocks non-loopback SafeHtml URLs", () => {
    render(
      <RenderIrView
        ir={{
          kind: "safeHtml",
          title: "phish.html",
          previewUrl: "https://external.invalid/evil.html",
          mime: "text/html",
          sandboxFlags: [],
        }}
      />,
    );
    expect(screen.getByTestId("ir-safe-html-blocked")).toBeTruthy();
  });
});
