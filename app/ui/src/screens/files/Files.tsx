// The Files view: the project's folder tree and the viewer at full size. The same panel as the side panel (⌘E).
import { useCurrentProject } from "../../projects/current";
import { FilesFor } from "../../files/host";

export function Files() {
  const { project } = useCurrentProject();
  return (
    <div className="v-screen v-files-screen">
      <FilesFor project={project} layout="full" />
    </div>
  );
}
