import React from "react";

interface DiffViewerProps {
  diff: string;
  filePath?: string | null;
  emptyText?: string;
}

export const DiffViewer: React.FC<DiffViewerProps> = ({
  diff,
  filePath,
  emptyText = "选择任意文件以查看差异",
}) => {
  if (!diff || !diff.trim()) {
    return <div className="diff-empty">{emptyText}</div>;
  }

  const lines = diff.split(/\r?\n/);

  return (
    <div className="diff-viewer">
      {filePath && <div className="diff-header mono">{filePath}</div>}
      <div className="diff-body mono">
        {lines.map((line, idx) => {
          let cls = "diff-line";
          if (line.startsWith("+++") || line.startsWith("---") || line.startsWith("diff --git") || line.startsWith("index ") || line.startsWith("new file")) {
            cls += " meta";
          } else if (line.startsWith("@@")) {
            cls += " hunk";
          } else if (line.startsWith("+")) {
            cls += " add";
          } else if (line.startsWith("-")) {
            cls += " del";
          }
          return (
            <div key={idx} className={cls}>
              <span className="diff-ln">{idx + 1}</span>
              <span className="diff-text">{line || " "}</span>
            </div>
          );
        })}
      </div>
    </div>
  );
};
