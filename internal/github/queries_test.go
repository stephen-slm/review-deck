package github

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"reflect"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/shurcooL/githubv4"
)

const executionError = "Something went wrong while executing your query on 2026-11-10T15:37:15Z. Please include `EA6A:29D133:15246AB:202630A:6AF33A26` when reporting this issue."

func TestIsTransientError(t *testing.T) {
	t.Parallel()
	tests := []struct {
		name string
		err  error
		want bool
	}{
		{name: "nil"},
		{name: "execution error", err: errors.New(executionError), want: true},
		{name: "bad gateway", err: errors.New("non-200 OK status code: 502 Bad Gateway"), want: true},
		{name: "gateway timeout", err: errors.New("non-200 OK status code: 504 Gateway Timeout"), want: true},
		{name: "validation error", err: errors.New("Field 'invalid' doesn't exist on type 'PullRequest'")},
		{name: "authentication error", err: errors.New("Bad credentials")},
		{name: "rate limit", err: errors.New("API rate limit exceeded")},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			if got := isTransientError(tt.err); got != tt.want {
				t.Errorf("isTransientError(%v) = %v, want %v", tt.err, got, tt.want)
			}
		})
	}
}

func TestReviewRequestSearchRetry(t *testing.T) {
	t.Parallel()
	searches := []struct {
		name  string
		fetch func(context.Context, *Client) (*PRPage, error)
	}{
		{
			name: "page",
			fetch: func(ctx context.Context, c *Client) (*PRPage, error) {
				return c.GetReviewRequestsMultiRepoPage(ctx, nil, "reviewer", time.Time{}, 10, "previous-page", false, false)
			},
		},
		{
			name: "poller",
			fetch: func(ctx context.Context, c *Client) (*PRPage, error) {
				prs, err := c.GetReviewRequestsForUser(ctx, "", "reviewer", time.Time{}, false, nil)
				return &PRPage{PullRequests: prs}, err
			},
		},
	}
	tests := []struct {
		name       string
		message    string
		persistent bool
		cancel     bool
		wantCalls  int
	}{
		{name: "recovers from execution error", message: executionError, wantCalls: 2},
		{name: "does not retry validation error", message: "invalid query", persistent: true, wantCalls: 1},
		{name: "stops after one retry", message: executionError, persistent: true, wantCalls: 2},
		{name: "cancels during backoff", message: executionError, cancel: true, wantCalls: 1},
	}
	for _, search := range searches {
		for _, tt := range tests {
			t.Run(search.name+"/"+tt.name, func(t *testing.T) {
				t.Parallel()
				synctest.Test(t, func(t *testing.T) {
					ctx, cancel := context.WithCancel(context.Background())
					defer cancel()
					calls := 0
					var originalVariables map[string]any
					client := &Client{graphql: githubv4.NewClient(&http.Client{
						Transport: queryRoundTripper(func(req *http.Request) (*http.Response, error) {
							calls++
							var request struct {
								Variables map[string]any `json:"variables"`
							}
							if err := json.NewDecoder(req.Body).Decode(&request); err != nil {
								t.Fatal(err)
							}
							if calls == 1 {
								originalVariables = request.Variables
							} else if !reflect.DeepEqual(request.Variables, originalVariables) {
								t.Errorf("retry changed query or pagination: got %v, want %v", request.Variables, originalVariables)
							}
							body := `{"data":{"search":{"issueCount":1,"pageInfo":{"hasNextPage":false,"endCursor":"last-page"},"nodes":[{"id":"PR_ok","number":42,"title":"ready"}]}}}`
							if calls == 1 || tt.persistent {
								// GraphQL can return partial data together with an error.
								payload := map[string]any{
									"data":   map[string]any{"search": map[string]any{"nodes": []any{map[string]any{"id": "PR_partial", "author": map[string]any{"login": "stale-author"}}}}},
									"errors": []any{map[string]any{"message": tt.message}},
								}
								encoded, err := json.Marshal(payload)
								if err != nil {
									t.Fatal(err)
								}
								body = string(encoded)
							}
							return &http.Response{StatusCode: http.StatusOK, Body: io.NopCloser(strings.NewReader(body)), Header: make(http.Header)}, nil
						}),
					})}
					if tt.cancel {
						client.SetLogFunc(func(_, detail string) {
							if strings.Contains(detail, "retrying") {
								cancel()
							}
						})
					}
					page, err := search.fetch(ctx, client)
					if calls != tt.wantCalls {
						t.Errorf("made %d requests, want %d", calls, tt.wantCalls)
					}
					switch {
					case tt.cancel:
						if !errors.Is(err, context.Canceled) {
							t.Errorf("error = %v, want context.Canceled", err)
						}
					case tt.persistent:
						if err == nil || !strings.Contains(err.Error(), tt.message) {
							t.Errorf("error = %v, want original GitHub error %q", err, tt.message)
						}
					default:
						if err != nil {
							t.Fatal(err)
						}
						if len(page.PullRequests) != 1 || page.PullRequests[0].NodeID != "PR_ok" || page.PullRequests[0].Author != "" {
							t.Errorf("unexpected PRs or leaked partial data: %+v", page.PullRequests)
						}
						if search.name == "page" && (page.PageInfo.TotalCount != 1 || page.PageInfo.EndCursor != "last-page" || page.PageInfo.HasNextPage) {
							t.Errorf("unexpected pagination: %+v", page.PageInfo)
						}
					}
				})
			})
		}
	}
}

func TestGetReviewRequestsMultiRepoPage(t *testing.T) {
	t.Parallel()
	tests := []struct {
		name       string
		directOnly bool
		wantQuery  string
	}{
		{
			name:      "includes team requests",
			wantQuery: "is:pr review-requested:reviewer is:open sort:updated-desc repo:owner/repo updated:>=2026-11-01" + botExclusions,
		},
		{
			name:       "direct requests only",
			directOnly: true,
			wantQuery:  "is:pr user-review-requested:@me is:open sort:updated-desc repo:owner/repo updated:>=2026-11-01" + botExclusions,
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			t.Parallel()
			client := &Client{graphql: githubv4.NewClient(&http.Client{
				Transport: queryRoundTripper(func(req *http.Request) (*http.Response, error) {
					var request struct {
						Variables struct {
							Query  string `json:"query"`
							First  int    `json:"first"`
							Cursor string `json:"cursor"`
						} `json:"variables"`
					}
					if err := json.NewDecoder(req.Body).Decode(&request); err != nil {
						t.Fatal(err)
					}
					if request.Variables.Query != tt.wantQuery {
						t.Errorf("query = %q, want %q", request.Variables.Query, tt.wantQuery)
					}
					if request.Variables.First != 5 || request.Variables.Cursor != "next-page" {
						t.Errorf("unexpected pagination: %+v", request.Variables)
					}
					body := `{"data":{"search":{"issueCount":1,"pageInfo":{"hasNextPage":true,"endCursor":"end-page"},"nodes":[{"id":"PR_direct"}]}}}`
					return &http.Response{
						StatusCode: http.StatusOK,
						Body:       io.NopCloser(strings.NewReader(body)),
						Header:     make(http.Header),
					}, nil
				}),
			})}
			page, err := client.GetReviewRequestsMultiRepoPage(
				context.Background(),
				[]string{"owner/repo"},
				"reviewer",
				time.Date(2026, time.November, 1, 0, 0, 0, 0, time.UTC),
				5,
				"next-page",
				true,
				tt.directOnly,
			)
			if err != nil {
				t.Fatal(err)
			}
			if len(page.PullRequests) != 1 || page.PullRequests[0].NodeID != "PR_direct" {
				t.Errorf("unexpected PRs: %+v", page.PullRequests)
			}
			if page.PageInfo.TotalCount != 1 || !page.PageInfo.HasNextPage || page.PageInfo.EndCursor != "end-page" {
				t.Errorf("unexpected page info: %+v", page.PageInfo)
			}
		})
	}
}

type queryRoundTripper func(*http.Request) (*http.Response, error)

func (f queryRoundTripper) RoundTrip(req *http.Request) (*http.Response, error) {
	return f(req)
}
