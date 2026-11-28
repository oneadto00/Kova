import React from "react";
import {
  Activity,
  BookOpen,
  Code2,
  Cpu,
  Database,
  FileCode,
  FileText,
  Film,
  Folder,
  GitBranch,
  Globe,
  Hammer,
  Image,
  Layers,
  Network,
  Package,
  Puzzle,
  Search,
  Server,
  Shield,
  Sliders,
  Sparkles,
  Terminal,
  Wrench,
  Zap,
} from "lucide-react";

interface ModuleIconProps {
  name?: string;
  ui?: string;
  size?: number;
  className?: string;
}

export const ModuleIcon: React.FC<ModuleIconProps> = ({
  name,
  ui,
  size = 15,
  className,
}) => {
  const key = (ui === "git" ? "git-branch" : name || "puzzle").toLowerCase();
  switch (key) {
    case "git-branch":
    case "git":
      return <GitBranch size={size} className={className} />;
    case "wrench":
    case "tools":
      return <Wrench size={size} className={className} />;
    case "terminal":
      return <Terminal size={size} className={className} />;
    case "file-text":
    case "doc":
    case "docs":
      return <FileText size={size} className={className} />;
    case "file-code":
      return <FileCode size={size} className={className} />;
    case "code":
    case "code2":
      return <Code2 size={size} className={className} />;
    case "cpu":
    case "hardware":
    case "chip":
      return <Cpu size={size} className={className} />;
    case "database":
    case "db":
      return <Database size={size} className={className} />;
    case "globe":
    case "web":
      return <Globe size={size} className={className} />;
    case "network":
      return <Network size={size} className={className} />;
    case "server":
    case "services":
      return <Server size={size} className={className} />;
    case "shield":
    case "security":
      return <Shield size={size} className={className} />;
    case "layers":
      return <Layers size={size} className={className} />;
    case "package":
    case "box":
      return <Package size={size} className={className} />;
    case "sparkles":
      return <Sparkles size={size} className={className} />;
    case "sliders":
      return <Sliders size={size} className={className} />;
    case "search":
      return <Search size={size} className={className} />;
    case "image":
      return <Image size={size} className={className} />;
    case "film":
    case "media":
      return <Film size={size} className={className} />;
    case "book-open":
    case "book":
      return <BookOpen size={size} className={className} />;
    case "folder":
      return <Folder size={size} className={className} />;
    case "hammer":
    case "build":
      return <Hammer size={size} className={className} />;
    case "activity":
      return <Activity size={size} className={className} />;
    case "zap":
      return <Zap size={size} className={className} />;
    default:
      return <Puzzle size={size} className={className} />;
  }
};
