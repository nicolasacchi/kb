import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useNavKb } from "../../hooks/useDocumentKb";
import { withKb } from "../../lib/navItems";

/** The way back from Lists and Notes, which are reached from the Library and have no door of their own. */
export default function LibraryBack() {
  const kb = useNavKb();
  return (
    <Link className="kb-libback" to={withKb("/", kb)}>
      <Icon.ArrowLeft aria-hidden="true" />
      Library
    </Link>
  );
}
