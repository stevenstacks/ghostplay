# Shows the Windows folder picker and writes the chosen path to -Out (empty file = cancelled).
# The tracker starts this in its own process, so tracking keeps running while the picker is open.
param([Parameter(Mandatory)][string]$Out)

$cs = @'
using System;
using System.Runtime.InteropServices;

public static class FolderPicker {
    [ComImport, Guid("DC1C5A9C-E88A-4dde-A5A1-60F82A20AEF7")] class FileOpenDialog { }

    [ComImport, Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellItem {
        void BindToHandler(); void GetParent();
        void GetDisplayName(uint sigdn, [MarshalAs(UnmanagedType.LPWStr)] out string name);
        void GetAttributes(); void Compare();
    }

    // Only the methods we call have real signatures; the others keep the vtable order.
    [ComImport, Guid("42f85136-db7e-439c-85f1-e4075d135fc8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IFileDialog {
        [PreserveSig] int Show(IntPtr parent);
        void SetFileTypes(); void SetFileTypeIndex(); void GetFileTypeIndex(); void Advise(); void Unadvise();
        void SetOptions(uint fos); void GetOptions(out uint fos);
        void SetDefaultFolder(); void SetFolder(); void GetFolder(); void GetCurrentSelection();
        void SetFileName(); void GetFileName();
        void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
        void SetOkButtonLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
        void SetFileNameLabel();
        void GetResult(out IShellItem item);
    }

    public static string Pick(IntPtr owner, string title) {
        var dlg = (IFileDialog)new FileOpenDialog();
        uint fos; dlg.GetOptions(out fos);
        dlg.SetOptions(fos | 0x20 | 0x40);          // FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM
        dlg.SetTitle(title);
        dlg.SetOkButtonLabel("Add folder");
        if (dlg.Show(owner) != 0) return null;       // cancelled
        IShellItem item; dlg.GetResult(out item);
        string path; item.GetDisplayName(0x80058000, out path);   // SIGDN_FILESYSPATH
        return path;
    }
}
'@
Add-Type -TypeDefinition $cs
Add-Type -AssemblyName System.Windows.Forms

# An invisible top-most owner window, so the picker opens in front of GhostPlay.
$owner = New-Object System.Windows.Forms.Form -Property @{
    TopMost = $true; ShowInTaskbar = $false; Opacity = 0; FormBorderStyle = 'None'
    StartPosition = 'CenterScreen'; Size = New-Object System.Drawing.Size(1, 1)
}
$owner.Show(); $owner.Activate()
$path = $null
try { $path = [FolderPicker]::Pick($owner.Handle, 'Choose a folder with games') } finally { $owner.Close() }
[IO.File]::WriteAllText($Out, [string]$path, (New-Object Text.UTF8Encoding $false))
