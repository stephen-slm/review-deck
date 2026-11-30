import type { github } from "../../wailsjs/go/models";

export function isDirectReviewRequest(pr: github.PullRequest, viewerLogin?: string): boolean {
  if (!viewerLogin) return false;
  const login = viewerLogin.toLowerCase();
  return (pr.reviewRequests || []).some(
    (request) => request.reviewerType === "user" && request.reviewer.toLowerCase() === login,
  );
}
