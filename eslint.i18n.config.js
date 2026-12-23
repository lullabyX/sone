import i18next from "eslint-plugin-i18next";
import tseslint from "typescript-eslint";

const MESSAGE = "Move this text to src/i18n/locales/en";

// Words that stay the same in every language.
const NAMES = [
  "SONE|TIDAL|Last\\.fm|Libre\\.fm|ListenBrainz|Discord",
  "[Ff]acebook|[Ii]nstagram|[Tt]ik[Tt]ok|[Ss]napchat|[Xx]",
  "FLAC|AAC|MQA|PCM|ALSA|DAC|MCP|OBS|PKCE|GPU|CPU|EP",
  "Hi-Res|HI-RES|Lossless|LOSSLESS|High|HIGH|LOW",
  "kHz|KHZ|Hz|kbps|dB|\\d+-bit|-BIT|v",
  "Ctrl|Alt|Shift|Enter|Escape|Esc|Tab|Space|Backspace|Del|End|PgUp|PgDn|Num|Numpad",
].join("|");

// Whole strings that must stay as they are.
const FIXED_STRINGS = [
  "TIDAL User", // stored placeholder that code compares against
  "E", // explicit badge
  "High Hopes|Pink Floyd|The Division Bell", // sample track in the Discord preview
  "SONE Miniplayer", // window title, matched by window managers
  "\\{track\\} by \\{artist\\} on \\{album\\}", // Discord status template
];

const name = `(?<!\\p{L})(?:${NAMES})(?!\\p{L})`;
const url = "[a-z][\\w+.-]*:\\u002F\\u002F\\S*";
const translationKey = "[a-z]\\w*(?:[.:]\\w+)+";
const NOT_TEXT = `(?:\\s*(?:${[url, translationKey, ...FIXED_STRINGS].join("|")})\\s*|(?:${name}|[^\\p{L}])*)$`;

const capitalizedWord =
  "(?<![\\p{L}\\d_.:\\u002F#-])\\p{Lu}\\p{Ll}+(?![\\p{L}\\d_=]|:\\S)";
const lowercaseWord = `(?<![^\\s"'“‘(\\u002F])(?!(?:${NAMES})(?!\\p{L}))\\p{Ll}{2,}(?:['’-]\\p{Ll}+)*(?![^\\s.,:;!?…)"'”’\\u002F])`;

// Strings with spaces that are code: class lists, CSS, selectors, shaders.
const CODE = [
  "(?<![^\\s:])-?(?:[mp][xytblr]?|[wh]|gap|inset|opacity|text|font|bg|border|cursor)-(?:\\[|\\d|th-|full|left|bold|medium|semibold|black|pointer|default)",
  "(?:gradient|rgba?|color-mix|var|rotate[XY])\\(",
  "\\((?:prefers-|resolution:)",
  "\\[(?:role|data-[\\w-]+)[=\\]]",
  "(?<!\\S)\\d*ms (?:linear|ease)",
  "^\\s*\\.[\\w-]+ \\{",
  "^#version ",
  "^mkdir -p ",
  '^\\{\\\\n *"mcpServers"',
].join("|");

const ANY_TEXT = `/^(?!${NOT_TEXT})/u`;
const PROSE = `/^(?!${NOT_TEXT})(?![^]*(?:${CODE}))(?=[^]*${capitalizedWord}|(?=[^]*\\s)[^]*${lowercaseWord})/u`;

// Finding an element by its label breaks once the label is translated.
const LABEL_SELECTOR = "/\\[(aria-label|title)[*^$]?=[\"'][^\"']/";

const strings = (pattern) =>
  `:matches(Literal[value=${pattern}], TemplateElement[value.raw=${pattern}])`;

// Anywhere the result of an expression is shown, every string that can become
// that result counts, whatever it looks like.
const BRANCH =
  ":matches(ConditionalExpression, LogicalExpression, TemplateLiteral, TSAsExpression, BinaryExpression[operator='+'])";
const shownIn = (parent, position = "") =>
  Array.from({ length: 12 }, (_, depth) => {
    const path = [...Array(depth).fill(BRANCH), strings(ANY_TEXT)];
    path[0] += position;
    return [parent, ...path].join(" > ");
  });

const FIELDS =
  "title|label|placeholder|subtitle|description|tooltip|message|msg|kicker|headline|detail|caption|spec|word|primary|secondary|tertiary|confirm|eyebrow|heading|header|hint";
const FIELD_NAME = `/^(${FIELDS})$|(Label|Title|Placeholder|Caption|Message|Heading|Hint|Text)$/`;
const ATTRIBUTE_NAME = `/^(${FIELDS}|alt|text|aria-(label|description|valuetext|roledescription))$|(Label|Title|Placeholder|Caption|Message|Heading|Hint|Text)$/`;
const TEXT_TABLE = "VariableDeclarator[id.name=/(WORD|LABEL|TITLE)S?$/i]";
const MESSAGE_FUNCTION =
  "/^(showToast|setStatus|setFailed|set\\w*(Error|Message))$/";

const TRANSLATE_CALL =
  "CallExpression:matches([callee.name='t'], [callee.property.name='t'])";

// Thrown errors can reach the screen through safeErrorMessage. These never do.
const DEVELOPER_ERRORS = [
  "use\\w+ (must be used|needs a) .*",
  "Not authenticated",
  "Playlist entry has no id",
  "The rest of (Loved Tracks|the playlist) didn't load",
  "image load failed|empty image|no 2d (canvas )?context",
  "failed to load image for cropping|canvas\\.toBlob failed|failed to read blob",
].join("|");

const NOT_SHOWN = [
  `${TRANSLATE_CALL} > :first-child`,
  `${TRANSLATE_CALL} > :first-child *`,
  "CallExpression[callee.object.name='console'] *",
  `NewExpression[callee.name='Error'] > [value=/^(${DEVELOPER_ERRORS})$/]`,
  "BinaryExpression[operator=/^([!=]==?|in)$/] > *",
  "CallExpression[callee.property.name=/^(includes|indexOf|startsWith|endsWith|split)$/] > *",
  "MemberExpression > *",
  "SwitchCase > .test",
  "Property > .key",
  "Property[key.name='name'][value.value='Custom'] > *", // stored theme name
  "CallExpression[callee.name='c'] > *", // key codes in shortcuts.ts
  "VariableDeclarator[id.name=/^(CODE_DISPLAY|[A-Z_]+_CODES)$/] *",
  "Property[key.name=/^(code|direction|animation|transition)$/] *",
  "VariableDeclarator[id.name='PRESET_THEMES'] *",
  "TSLiteralType *",
  "ImportDeclaration *",
  "JSXAttribute[name.name=/^(className|style|type|id|key|role|d|href|src|preserveAspectRatio)$|^data-/] *",
].join(", ");

const HARDCODED_TEXT = [
  ...shownIn(":matches(JSXElement, JSXFragment) > JSXExpressionContainer"),
  ...shownIn(`JSXAttribute[name.name=${ATTRIBUTE_NAME}]`),
  ...shownIn(
    `JSXAttribute[name.name=${ATTRIBUTE_NAME}] > JSXExpressionContainer`,
  ),
  ...shownIn(
    `Property:matches([key.name=${FIELD_NAME}], [key.value=${ATTRIBUTE_NAME}]):not(NewExpression[callee.name='CustomEvent'] *)`,
    ":not(.key)",
  ),
  ...shownIn(`VariableDeclarator[id.name=${FIELD_NAME}]`),
  ...shownIn(`${TEXT_TABLE} > ObjectExpression > Property`, ":not(.key)"),
  ...shownIn(`AssignmentPattern[left.name=${FIELD_NAME}]`),
  ...shownIn(`CallExpression[callee.name=${MESSAGE_FUNCTION}]`, ":first-child"),
  ...shownIn("CallExpression[callee.name='safeErrorMessage']", ":nth-child(2)"),
  // i18next/no-literal-string skips JSX in these two places.
  `:matches(VariableDeclarator[id.name=/^[A-Z_-]+$/], AssignmentPattern) JSXText[value=${ANY_TEXT}]`,
  strings(LABEL_SELECTOR),
  `${strings(PROSE)}:not(${NOT_SHOWN})`,
].join(", ");

// Files whose text has not been moved yet. Each task removes its own.
const UNCONVERTED = [
  // Task 7: sign-in, navigation, search, home and shared parts
  "src/api/tidal.ts",
  "src/components/AboutModal.tsx",
  "src/components/AiBadge.tsx",
  "src/components/AppInitializer.tsx",
  "src/components/CardScrollSection.tsx",
  "src/components/DebouncedFilterInput.tsx",
  "src/components/ErrorBoundary.tsx",
  "src/components/ExplorePage.tsx",
  "src/components/ExploreSubPage.tsx",
  "src/components/FeedPage.tsx",
  "src/components/Header.tsx",
  "src/components/Home.tsx",
  "src/components/HomeSection.tsx",
  "src/components/Login.tsx",
  "src/components/MediaGrid.tsx",
  "src/components/NotFoundPage.tsx",
  "src/components/QualityBadge.tsx",
  "src/components/RewindArt.tsx",
  "src/components/SearchBar.tsx",
  "src/components/SearchView.tsx",
  "src/components/Sidebar.tsx",
  "src/components/SourcePlayButton.tsx",
  "src/components/TitleBar.tsx",
  "src/components/TrackArtists.tsx",
  "src/components/UserMenu.tsx",
  "src/components/ViewAllPage.tsx",
  "src/hooks/useHomeFeed.ts",
  "src/hooks/useMcpBridge.ts",
  "src/hooks/usePlaylists.ts",
  "src/hooks/useProxyNotice.ts",
  "src/lib/contentFilter.ts",
  "src/lib/feedGrouping.ts",
  "src/utils/itemHelpers.ts",
  // Task 8: library, collections, track lists and menus
  "src/components/AddToPlaylistMenu.tsx",
  "src/components/AlbumView.tsx",
  "src/components/ArtistPage.tsx",
  "src/components/ArtistTracksPage.tsx",
  "src/components/AvatarCropper.tsx",
  "src/components/FavoritesView.tsx",
  "src/components/FolderContextMenu.tsx",
  "src/components/LibraryViewAll.tsx",
  "src/components/MediaContextMenu.tsx",
  "src/components/MixPage.tsx",
  "src/components/MoveToFolderMenu.tsx",
  "src/components/PlaylistView.tsx",
  "src/components/ProfileEditModal.tsx",
  "src/components/ProfilePage.tsx",
  "src/components/ProfilePlaylistsPage.tsx",
  "src/components/SaveForLaterMenuItem.tsx",
  "src/components/SaveForLaterNavButton.tsx",
  "src/components/SaveForLaterPage.tsx",
  "src/components/SelectionContextMenu.tsx",
  "src/components/SelectionPill.tsx",
  "src/components/SocialLinks.tsx",
  "src/components/SocialMediaPanel.tsx",
  "src/components/SortDropdown.tsx",
  "src/components/TrackContextMenu.tsx",
  "src/components/TrackList.tsx",
  "src/constants/sortOptions.ts",
  "src/hooks/useMediaPlay.ts",
  "src/hooks/usePlaybackActions.ts",
  "src/hooks/usePlaySource.ts",
  "src/hooks/useSelectionActions.ts",
  "src/lib/saveForLater.ts",
  // Task 9: player, lyrics and signal path
  "src/components/MaximizedPlayer.tsx",
  "src/components/MiniPlayer.tsx",
  "src/components/NowPlayingDrawer.tsx",
  "src/components/PlayerBar.tsx",
  "src/components/signal-path/flow.ts",
  "src/components/signal-path/FlowDiagramBody.tsx",
  "src/components/signal-path/types.ts",
  "src/components/SignalPathPanel.tsx",
  "src/components/VideoPlayer.tsx",
  "src/components/VolumeSlider.tsx",
  "src/hooks/useMiniplayerEmitter.ts",
  "src/lib/previewNotice.ts",
  // Task 10: settings, shortcuts and updates
  "src/api/render.ts",
  "src/components/ProxyNoticeBanner.tsx",
  "src/components/RenderTrialDialog.tsx",
  "src/components/settings/ColorPicker.tsx",
  "src/components/settings/ContentOffDialog.tsx",
  "src/components/settings/DiscordTab.tsx",
  "src/components/settings/GeneralTab.tsx",
  "src/components/settings/McpTab.tsx",
  "src/components/settings/NetworkTab.tsx",
  "src/components/settings/OverlayTab.tsx",
  "src/components/settings/PlaybackTab.tsx",
  "src/components/settings/proxySubmit.ts",
  "src/components/settings/QualityPicker.tsx",
  "src/components/settings/RenderingSection.tsx",
  "src/components/settings/ScrobbleTab.tsx",
  "src/components/settings/SettingsSheet.tsx",
  "src/components/settings/ThemesTab.tsx",
  "src/components/settings/UpdatesSection.tsx",
  "src/components/settings/UtilitiesTab.tsx",
  "src/lib/appimageUpdate.ts",
  "src/lib/shortcuts.ts",
  // Task 11: TV mode
  "src/components/tv/TvAbout.tsx",
  "src/components/tv/TvApp.tsx",
  "src/components/tv/TvArtistScreen.tsx",
  "src/components/tv/TvCollection.tsx",
  "src/components/tv/TvCrashScreen.tsx",
  "src/components/tv/tvErrorText.ts",
  "src/components/tv/TvFeedScreen.tsx",
  "src/components/tv/tvFields.ts",
  "src/components/tv/TvHome.tsx",
  "src/components/tv/tvItems.ts",
  "src/components/tv/TvKeyboard.tsx",
  "src/components/tv/TvListScreen.tsx",
  "src/components/tv/TvLogin.tsx",
  "src/components/tv/TvLyrics.tsx",
  "src/components/tv/TvMarginCalibration.tsx",
  "src/components/tv/tvMenu.ts",
  "src/components/tv/TvMenuHost.tsx",
  "src/components/tv/TvMiniBar.tsx",
  "src/components/tv/TvNowPlaying.tsx",
  "src/components/tv/TvPageScreen.tsx",
  "src/components/tv/TvParts.tsx",
  "src/components/tv/tvPlaylistAdd.ts",
  "src/components/tv/TvProfileScreen.tsx",
  "src/components/tv/TvPrompt.tsx",
  "src/components/tv/TvProxyNotice.tsx",
  "src/components/tv/tvSaveForLater.ts",
  "src/components/tv/TvSearch.tsx",
  "src/components/tv/TvSearchResultsScreen.tsx",
  "src/components/tv/TvSettings.tsx",
  "src/components/tv/tvSignalPath.ts",
  "src/components/tv/tvSort.ts",
  "src/components/tv/TvTrackListScreen.tsx",
  "src/components/tv/TvVolumeHud.tsx",
  "src/components/tv/useTvKeyRouter.ts",
  "src/components/tv/useTvLike.ts",
  "src/components/tv/useTvPaged.ts",
  "src/components/tv/useTvPlayback.ts",
];

export default [
  {
    ignores: [
      "**/*.test.{ts,tsx}",
      "src/components/tv/tvTestUtils.tsx",
      "src/lib/saveForLater.fixture.ts",
      "src/i18n/**",
      ...UNCONVERTED,
    ],
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    languageOptions: { parser: tseslint.parser },
    // Exceptions belong in this file, not in comments.
    linterOptions: {
      noInlineConfig: true,
      reportUnusedDisableDirectives: "off",
    },
    plugins: { i18next },
    rules: {
      "i18next/no-literal-string": [
        "error",
        {
          mode: "jsx-text-only",
          words: { exclude: [new RegExp(`^${NOT_TEXT}`, "u")] },
          "object-properties": { exclude: [] },
          "jsx-components": { exclude: [] },
          message: MESSAGE,
        },
      ],
      "no-restricted-syntax": [
        "error",
        { selector: HARDCODED_TEXT, message: MESSAGE },
      ],
    },
  },
];
