## Install the editor

Choose the [Windows or Linux editor download](../../#download) for your system. The separate **mallet-session** package is for [hosting shared maps](../multiplayer/).

* **Windows** — Put the x64 executable in a folder you can write to, then run it. A writable folder lets the [updater](../updates/) replace the program.
* **Linux** — Extract the Linux x64 archive. Open a terminal in the extracted directory and run **./mallet**. If the executable bit was lost during extraction, run **chmod +x mallet** first.

Open **Tools → Game Folder** and choose the folder containing **gameinfo.txt**. Check **Edit → Mallet Options → Game** if the Steam library or mounted content is missing. For custom entity definitions, use **Tools → Add Game Data Files (FGD)**. An FGD describes classes, fields and connections. It cannot supply missing textures or model files.

## Check the installation

1. Open a known VMF with **Ctrl+O**. Press **Ctrl+R** with nothing selected to frame the map in the 3D view.
2. Open **Browse** in the Texture panel and check for a material from your game. Open **Tools → Model Browser** and preview a prop.
3. Press **Shift+E** and look for a class specific to your game. If the class list is incomplete, check which FGD files are loaded.
4. Save a local test map and press **F9**. If the map opens but compilation fails, verify the paths in **Mallet Options → Compile tools**.

For a guided exercise, [make your first map](../first-map/).
