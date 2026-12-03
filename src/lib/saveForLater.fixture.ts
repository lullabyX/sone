import type { RawSaveForLaterPage } from "./saveForLater";

const art = (id: string, uuidPath: string) => ({ id, type: "artworks", attributes: { mediaType: "IMAGE", files: [160, 320, 640].map((w) => ({ href: `https://resources.tidal.com/images/${uuidPath}/${w}x${w}.jpg`, meta: { width: w, height: w } })) } });
export const saveForLaterFixture: RawSaveForLaterPage = {
  nextCursor: "next1",
  data: [
    { id: "3bf73111-66a6-4441-9605-1bfdccdf43a0", type: "playlists", meta: { addedAt: "2026-12-03T13:48:04Z" } },
    { id: "464420492", type: "videos", meta: { addedAt: "2026-12-03T13:48:01Z" } },
    { id: "0018a730b22362afee1db40a1f0d38", type: "playlists", meta: { addedAt: "2026-12-03T13:47:37Z" } },
    { id: "282500342", type: "albums", meta: { addedAt: "2026-12-03T13:46:40Z" } },
    { id: "5386709", type: "artists", meta: { addedAt: "2026-12-03T13:46:33Z" } },
    { id: "360984222", type: "tracks", meta: { addedAt: "2026-12-03T13:46:26Z" } },
    { id: "999", type: "albums", meta: { addedAt: "2026-12-03T13:40:00Z" } }, // no included resource
  ],
  included: [
    { id: "3bf73111-66a6-4441-9605-1bfdccdf43a0", type: "playlists", attributes: { name: "Pop: RISING (Video)", playlistType: "EDITORIAL", numberOfTrackItems: 0, numberOfVideoItems: 75 }, relationships: { coverArt: { data: [{ id: "pa", type: "artworks" }] } } },
    { id: "464420492", type: "videos", attributes: { title: "Sweat", duration: "PT3M8S", explicit: false }, relationships: { artists: { data: [{ id: "11250", type: "artists" }] }, thumbnailArt: { data: [{ id: "va", type: "artworks" }] } } },
    { id: "0018a730b22362afee1db40a1f0d38", type: "playlists", attributes: { name: "Freesol", description: "Seven Lions", playlistType: "MIX" }, relationships: { coverArt: { data: [{ id: "ma", type: "artworks" }] } } },
    { id: "282500342", type: "albums", attributes: { title: "The Dark Side Of The Moon (50th Anniversary) [2023 Remaster]", explicit: true }, relationships: { artists: { data: [{ id: "9706", type: "artists" }] }, coverArt: { data: [{ id: "aa", type: "artworks" }] } } },
    { id: "5386709", type: "artists", attributes: { name: "Halsey" }, relationships: { profileArt: { data: [{ id: "ra", type: "artworks" }] } } },
    { id: "360984222", type: "tracks", attributes: { title: "Closer", duration: "PT4M6S", explicit: false }, relationships: { artists: { data: [{ id: "5386709", type: "artists" }, { id: "4818468", type: "artists" }] }, albums: { data: [{ id: "77", type: "albums" }] } } },
    { id: "77", type: "albums", attributes: { title: "Closer" }, relationships: { coverArt: { data: [{ id: "ta", type: "artworks" }] } } },
    { id: "11250", type: "artists", attributes: { name: "Melanie C" } },
    { id: "9706", type: "artists", attributes: { name: "Pink Floyd" } },
    { id: "4818468", type: "artists", attributes: { name: "The Chainsmokers" } },
    art("pa", "aa11aa11/bbbb/cccc/dddd/eeeeeeeeeeee"), art("va", "f00a6b6b/bca6/4d2a/8a78/5e143fb9b848"),
    art("ma", "11111111/2222/3333/4444/555555555555"), art("aa", "a1a1a1a1/b2b2/c3c3/d4d4/e5e5e5e5e5e5"),
    art("ra", "abcdabcd/abcd/abcd/abcd/abcdabcdabcd"), art("ta", "99999999/8888/7777/6666/555555555555"),
  ],
};
