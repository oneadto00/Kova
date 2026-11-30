import React from "react";
import type { ArtifactRecord, ExportFormat, RenderIr, TopologyNode } from "../types/protocol";
import { ArtifactListView } from "./ArtifactListView";
import { ChartSpecView } from "./ChartSpecView";
import { CodeTextView } from "./CodeTextView";
import { DataTableView } from "./DataTableView";
import { DiffView } from "./DiffView";
import { MarkdownView } from "./MarkdownView";
import { SafeHtmlView } from "./SafeHtmlView";
import { TestReportView } from "./TestReportView";
import { TopologyGraphView } from "./TopologyGraphView";
import { TreeJsonView } from "./TreeJsonView";

export interface RenderIrViewProps {
  ir: RenderIr;
  highlightLine?: number;
  onRequestCodePage?: (startLine: number) => void;
  onFetchTablePage?: (cursor: string) => void;
  onExportTable?: (format: ExportFormat) => void;
  loadingTableMore?: boolean;
  onRerunFailedCheck?: (checkId: string) => void;
  onSelectTopologyNode?: (node: TopologyNode) => void;
  onPreviewArtifact?: (artifact: ArtifactRecord) => void;
  onConvertArtifact?: (artifact: ArtifactRecord) => void;
  onOpenInIde?: (filePath: string, line?: number, col?: number) => void;
}

export const RenderIrView: React.FC<RenderIrViewProps> = ({
  ir,
  highlightLine,
  onRequestCodePage,
  onFetchTablePage,
  onExportTable,
  loadingTableMore,
  onRerunFailedCheck,
  onSelectTopologyNode,
  onPreviewArtifact,
  onConvertArtifact,
  onOpenInIde,
}) => {
  switch (ir.kind) {
    case "codeText":
      return (
        <CodeTextView
          content={ir.content}
          language={ir.language}
          filePath={ir.filePath}
          startLine={ir.startLine}
          totalLines={ir.totalLines}
          truncated={ir.truncated}
          highlightLine={highlightLine}
          onRequestPage={onRequestCodePage}
          onOpenInIde={onOpenInIde}
        />
      );
    case "markdown":
      return <MarkdownView content={ir.content} title={ir.title} toc={ir.toc} />;
    case "dataTable":
      return (
        <DataTableView
          title={ir.title}
          page={ir.page}
          sortable={ir.sortable}
          filterable={ir.filterable}
          onFetchPage={onFetchTablePage}
          onExport={onExportTable}
          loadingMore={loadingTableMore}
        />
      );
    case "chartSpec":
      return (
        <ChartSpecView
          title={ir.title}
          chartType={ir.chartType}
          xLabel={ir.xLabel}
          yLabel={ir.yLabel}
          series={ir.series}
        />
      );
    case "treeJson":
      return <TreeJsonView title={ir.title} root={ir.root} />;
    case "diffView":
      return (
        <DiffView
          title={ir.title}
          mode={ir.mode}
          leftLabel={ir.leftLabel}
          rightLabel={ir.rightLabel}
          hunks={ir.hunks}
          structuredChanges={ir.structuredChanges}
        />
      );
    case "safeHtml":
      return (
        <SafeHtmlView
          title={ir.title}
          previewUrl={ir.previewUrl}
          mime={ir.mime}
          sandboxFlags={ir.sandboxFlags}
        />
      );
    case "testReport":
      return (
        <TestReportView
          report={ir.report}
          onRerunFailed={onRerunFailedCheck}
          onOpenInIde={onOpenInIde}
        />
      );
    case "topologyGraph":
      return (
        <TopologyGraphView
          title={ir.title}
          nodes={ir.nodes}
          edges={ir.edges}
          onSelectNode={onSelectTopologyNode}
        />
      );
    case "artifactList":
      return (
        <ArtifactListView
          title={ir.title}
          artifacts={ir.artifacts}
          onPreviewArtifact={onPreviewArtifact}
          onConvertArtifact={onConvertArtifact}
        />
      );
  }
};
