import { describe, expect, it } from "vitest";
import { KovaRpcError } from "../api/daemon";

describe("KovaRpcError safety gate helpers", () => {
  it("extracts approvalId and classifies approvalRequired / readOnlyLocked", () => {
    const approvalErr = new KovaRpcError({
      kind: "rpc",
      code: "approvalRequired",
      message: "Approval needed for prod mutation",
      data: { approvalId: "apr-42" },
    });
    expect(approvalErr.isApprovalRequired).toBe(true);
    expect(approvalErr.isReadOnlyLocked).toBe(false);
    expect(approvalErr.approvalId).toBe("apr-42");

    const lockedErr = new KovaRpcError({
      kind: "rpc",
      code: "readOnlyLocked",
      message: "Prod connection is locked read-only",
    });
    expect(lockedErr.isReadOnlyLocked).toBe(true);
    expect(lockedErr.isApprovalRequired).toBe(false);
    expect(lockedErr.approvalId).toBeUndefined();
  });
});
