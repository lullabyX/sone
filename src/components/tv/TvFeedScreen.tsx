import { useCallback, useEffect } from "react";
import { useAtomValue, useSetAtom } from "jotai";
import { useTranslation } from "react-i18next";
import { getFeed, markFeedSeen } from "../../api/tidal";
import { authTokensAtom } from "../../atoms/auth";
import { feedUnseenCountAtom } from "../../atoms/ui";
import i18n from "../../i18n";
import { groupFeedByPeriod } from "../../lib/feedGrouping";
import { useTvInitialFocus } from "./TvNavContext";
import { TvError, TvGrid, TvSpinner } from "./TvParts";
import { feedEntries } from "./tvItems";
import { useTvLoader } from "./useTvLoader";

const storedName = "Feed";

/** New releases from followed artists and history mixes, grouped by period
 *  ("This month", "Last month", "Older") as on the desktop Feed page. Each
 *  group is a grid, so everything TIDAL returns is in view by scrolling
 *  down rather than hidden at the end of a long row. */
export default function TvFeedScreen() {
  const { t } = useTranslation(["tv", "common"]);
  const userId = useAtomValue(authTokensAtom)?.user_id;
  const setUnseenCount = useSetAtom(feedUnseenCountAtom);
  const load = useCallback(
    () =>
      userId == null
        ? Promise.reject(new Error(i18n.t("common:notSignedIn")))
        : getFeed(userId),
    [userId],
  );
  const { data, error, retry } = useTvLoader(load, t("feed.loadFailed"));

  // Opening the feed marks it seen, even when it fails to load (as on the
  // desktop).
  useEffect(() => {
    if (userId == null) return;
    setUnseenCount(0);
    markFeedSeen(userId).catch(() => {});
  }, [userId, setUnseenCount]);

  useTvInitialFocus(data !== null || error !== null);

  if (error) return <TvError message={error} onRetry={retry} />;
  if (!data) return <TvSpinner screen />;

  const groups = groupFeedByPeriod(data.items, new Date())
    .map((g) => ({ ...g, entries: feedEntries(g.items) }))
    .filter((g) => g.entries.length > 0);

  return (
    <div className="pt-[2.5rem] pb-[3rem]">
      <h1 className="text-[2rem] font-extrabold text-th-text-primary px-[3rem] mb-[1rem]">
        {t("common:feed")}
      </h1>
      {groups.length === 0 ? (
        <p className="px-[3rem] text-[0.85rem] text-th-text-muted">
          {t("feed.empty")}
        </p>
      ) : (
        groups.map((g) => (
          <section key={g.period} className="mb-[1.5rem]">
            <h2 className="text-[1.05rem] font-bold text-th-text-primary mb-[0.2rem] px-[3rem]">
              {g.label}
            </h2>
            <TvGrid
              entries={g.entries}
              queueId={`feed:${g.period}`}
              name={storedName}
            />
          </section>
        ))
      )}
    </div>
  );
}
