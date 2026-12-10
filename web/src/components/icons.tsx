import type { ComponentType } from 'react';
import {
  DotsThree as PhDotsThree,
  Moon as PhMoon,
  Sun as PhSun,
  Palette as PhPalette,
  SlidersHorizontal as PhSlidersHorizontal,
  Cpu as PhCpu,
  NotePencil as PhNotePencil,
  ArrowCounterClockwise as PhArrowCounterClockwise,
  ArrowLeft as PhArrowLeft,
  ArrowRight as PhArrowRight,
  ArrowSquareOut as PhArrowSquareOut,
  ArrowUpRight as PhArrowUpRight,
  ArrowsClockwise as PhArrowsClockwise,
  CaretRight as PhCaretRight,
  ChatText as PhChatText,
  Check as PhCheck,
  ClipboardText as PhClipboardText,
  ClockCounterClockwise as PhClockCounterClockwise,
  Copy as PhCopy,
  CornersOut as PhCornersOut,
  Download as PhDownload,
  FileVideo as PhFileVideo,
  FilmSlate as PhFilmSlate,
  FilmStrip as PhFilmStrip,
  FolderOpen as PhFolderOpen,
  Gear as PhGear,
  Globe as PhGlobe,
  Image as PhImage,
  MagicWand as PhMagicWand,
  MapPin as PhMapPin,
  Microphone as PhMicrophone,
  ListDashes as PhListDashes,
  MusicNote as PhMusicNote,
  Pause as PhPause,
  Pencil as PhPencil,
  Play as PhPlay,
  Plug as PhPlug,
  Plus as PhPlus,
  Question as PhQuestion,
  Robot as PhRobot,
  Scissors as PhScissors,
  SidebarSimple as PhSidebarSimple,
  SkipBack as PhSkipBack,
  SkipForward as PhSkipForward,
  Sparkle as PhSparkle,
  SpeakerHigh as PhSpeakerHigh,
  SpeakerSlash as PhSpeakerSlash,
  SquareHalfBottom as PhSquareHalfBottom,
  SplitHorizontal as PhSplitHorizontal,
  SquaresFour as PhSquaresFour,
  Stack as PhStack,
  Subtitles as PhSubtitles,
  Trash as PhTrash,
  Upload as PhUpload,
  Waveform as PhWaveform,
  X as PhX,
  List as PhList,
  Lock as PhLock,
  Books as PhBooks,
  MagnifyingGlass as PhMagnifyingGlass,
} from '@phosphor-icons/react';

export type IconWeight = 'thin' | 'light' | 'regular' | 'bold' | 'fill' | 'duotone';

interface GlyphProps {
  size?: number;
  weight?: IconWeight;
  /** Shorthand for the pressed state: a filled glyph, the way native tools mark "on". */
  active?: boolean;
  className?: string;
  'aria-hidden'?: boolean | 'true' | 'false';
}

function glyph(Component: ComponentType<{ size?: number; weight?: IconWeight; className?: string }>) {
  return function Glyph({ size = 14, weight, active, className, ...rest }: GlyphProps) {
    return (
      <Component
        size={size}
        weight={active ? 'fill' : (weight ?? 'regular')}
        className={className}
        aria-hidden={rest['aria-hidden'] ?? true}
      />
    );
  };
}

/*
 * One icon set for the whole console: Phosphor (MIT), regular weight at rest and
 * filled when a tool is on. The exports keep the names the features already use,
 * so swapping the set is an import-path change, not a rewrite.
 */
export const ArrowLeft = glyph(PhArrowLeft);
export const ArrowRight = glyph(PhArrowRight);
export const ArrowUpRight = glyph(PhArrowUpRight);
export const AudioLines = glyph(PhWaveform);
export const Bot = glyph(PhRobot);
export const Check = glyph(PhCheck);
export const CaretRight = glyph(PhCaretRight);
export const ChevronRight = glyph(PhCaretRight);
export const Clapperboard = glyph(PhFilmSlate);
export const ClipboardCheck = glyph(PhClipboardText);
export const Copy = glyph(PhCopy);
export const Download = glyph(PhDownload);
export const ExternalLink = glyph(PhArrowSquareOut);
export const FileVideo = glyph(PhFileVideo);
export const Film = glyph(PhFilmStrip);
export const FolderKanban = glyph(PhFolderOpen);
export const FolderOpen = glyph(PhFolderOpen);
export const Globe = glyph(PhGlobe);
export const Grid2x2 = glyph(PhSquaresFour);
export const HelpCircle = glyph(PhQuestion);
export const History = glyph(PhClockCounterClockwise);
export const Image = glyph(PhImage);
export const Layers = glyph(PhStack);
export const Library = glyph(PhBooks);
export const List = glyph(PhList);
export const Lock = glyph(PhLock);
export const MapPin = glyph(PhMapPin);
export const Menu = glyph(PhListDashes);
export const Mic = glyph(PhMicrophone);
export const Maximize2 = glyph(PhCornersOut);
export const MessageSquareText = glyph(PhChatText);
export const Music = glyph(PhMusicNote);
export const PanelBottom = glyph(PhSquareHalfBottom);
export const PanelLeft = glyph(PhSidebarSimple);
export const PanelTop = glyph(PhSplitHorizontal);
export const Pause = glyph(PhPause);
export const Pencil = glyph(PhPencil);
export const Play = glyph(PhPlay);
export const Plug = glyph(PhPlug);
export const Plus = glyph(PhPlus);
export const RefreshCw = glyph(PhArrowsClockwise);
export const RotateCcw = glyph(PhArrowCounterClockwise);
export const Scissors = glyph(PhScissors);
export const Search = glyph(PhMagnifyingGlass);
export const Settings2 = glyph(PhGear);
export const Sparkles = glyph(PhSparkle);
export const StepBack = glyph(PhSkipBack);
export const StepForward = glyph(PhSkipForward);
export const Subtitles = glyph(PhSubtitles);
export const Trash2 = glyph(PhTrash);
export const Upload = glyph(PhUpload);
export const Volume2 = glyph(PhSpeakerHigh);
export const VolumeX = glyph(PhSpeakerSlash);
export const Wand = glyph(PhMagicWand);
export const X = glyph(PhX);
export const Dots = glyph(PhDotsThree);
export const Moon = glyph(PhMoon);
export const Sun = glyph(PhSun);
export const Palette = glyph(PhPalette);
export const Sliders = glyph(PhSlidersHorizontal);
export const Cpu = glyph(PhCpu);
export const Note = glyph(PhNotePencil);
