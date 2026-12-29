/**
 * @mattrax/ui — the dashboard's opinionated component library.
 *
 * Behaviour comes from ui-sdk; surfaces, type, spacing and motion are ours.
 * Import the stylesheet once from the app entry: `@mattrax/ui/styles.css`.
 */

export { Badge, badgeVariants, type BadgeProps } from "./primitives/badge";

export { Button, buttonVariants, type ButtonProps } from "./primitives/button";

export {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardLabel,
  CardTitle,
} from "./layout/card";

export { default as CodeInput, type CodeInputProps } from "./primitives/code-input";

export { Checkbox, CheckboxField, Switch } from "./primitives/controls";

export {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "./overlays/dialog";

export { Alert, Breadcrumb, EmptyState, type AlertTone } from "./feedback";

export {
  ArrowRight,
  ArrowUpRight,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronsUpDown,
  CircleCheck,
  Copy,
  CreditCard,
  Eye,
  EyeOff,
  Filter,
  Info,
  KeyRound,
  Mail,
  Plus,
  Search,
  Server,
  TriangleAlert,
  X,
} from "./icons";

export {
  defaultFilter,
  FilterBar,
  filterOperatorLabel,
  filterOperators,
  filterValueLabel,
  type FilterAdvanced,
  type FilterBarProps,
  type FilterCondition,
  type FilterField,
  type FilterFieldKind,
  type FilterOperator,
  type FilterOption,
} from "./data/filter";

export { Field, FieldError, FieldHint, Input, Label, Textarea } from "./primitives/input";

export { HoverCard, HoverCardContent, HoverCardTrigger } from "./overlays/hover-card";

export {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "./overlays/menu";

export {
  Page,
  PageActions,
  PageDescription,
  PageHeader,
  PageHeaderBody,
  PageTitle,
  Stat,
} from "./layout/page";

export { default as PasswordInput, type PasswordInputProps } from "./primitives/password-input";

export { Avatar, IdentityRow, Kbd, Separator, Skeleton } from "./primitives/primitives";

export {
  NativeSelect,
  Select,
  SelectChevron,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "./primitives/select";

export { SegmentedControl, SegmentedControlItem } from "./primitives/segmented-control";

export {
  Sheet,
  SheetClose,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "./overlays/sheet";

export { default as Spinner } from "./primitives/spinner";

export {
  default as DotMatrix,
  type DotMatrixPattern,
  type DotMatrixProps,
  type DotMatrixSize,
  type DotMatrixState,
} from "./data/dot-matrix";

export { default as LoadingState, type LoadingStateProps } from "./data/loading-state";

export {
  IndeterminateBar,
  Progress,
  SegmentedProgress,
  type IndeterminateBarProps,
  type ProgressProps,
  type ProgressSegment,
  type ProgressTone,
  type SegmentedProgressProps,
} from "./primitives/progress";

export {
  Table,
  TableBody,
  TableCaption,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "./data/table";

export { Tabs, TabsIndicator, TabsList, TabsPanel, TabsTab } from "./layout/tabs";

export { Tooltip, TooltipContent, TooltipTrigger } from "./overlays/tooltip";

export { cn } from "./lib/cn";
