import * as vscode from 'vscode';
import { exec } from 'child_process';
import { promisify } from 'util';

const execAsync = promisify(exec);

export function activate(context: vscode.ExtensionContext) {
    const config = vscode.workspace.getConfiguration('i-self');
    const iSelfPath = config.get<string>('path', 'i-self');

    async function runISelf(args: string[]): Promise<string> {
        try {
            const { stdout } = await execAsync(`${iSelfPath} ${args.join(' ')}`);
            return stdout;
        } catch (error: any) {
            vscode.window.showErrorMessage(`i-self error: ${error.message}`);
            return '';
        }
    }

    // List snippets command
    const listSnippets = vscode.commands.registerCommand('i-self.snippets.list', async () => {
        const output = await runISelf(['snippet', 'ls']);
        const panel = vscode.window.createWebviewPanel(
            'i-self-snippets',
            'i-self Snippets',
            vscode.ViewColumn.One,
            {}
        );
        panel.webview.html = `<pre style="font-family: monospace; padding: 20px;">${output}</pre>`;
    });

    // Add snippet command
    const addSnippet = vscode.commands.registerCommand('i-self.snippets.add', async () => {
        const editor = vscode.window.activeTextEditor;
        if (!editor) {
            vscode.window.showWarningMessage('No active editor');
            return;
        }

        const selection = editor.selection;
        const code = editor.document.getText(selection);
        
        if (!code.trim()) {
            vscode.window.showWarningMessage('No code selected');
            return;
        }

        const title = await vscode.window.showInputBox({
            prompt: 'Snippet title',
            placeHolder: 'My awesome snippet'
        });
        
        if (!title) return;

        const language = editor.document.languageId;
        
        await runISelf(['snippet', 'add', title, code, language]);
        vscode.window.showInformationMessage('Snippet saved!');
    });

    // Search snippets command
    const searchSnippets = vscode.commands.registerCommand('i-self.snippets.search', async () => {
        const query = await vscode.window.showInputBox({
            prompt: 'Search snippets',
            placeHolder: 'Enter search term...'
        });
        
        if (!query) return;
        
        const output = await runISelf(['snippet', 'search', query]);
        const panel = vscode.window.createWebviewPanel(
            'i-self-search',
            'i-self Search',
            vscode.ViewColumn.One,
            {}
        );
        panel.webview.html = `<pre style="font-family: monospace; padding: 20px;">${output}</pre>`;
    });

    // Show status command
    const showStatus = vscode.commands.registerCommand('i-self.status', async () => {
        const output = await runISelf(['status']);
        vscode.window.showInformationMessage(output.substring(0, 100));
    });

    // Start tracking command
    const startTracking = vscode.commands.registerCommand('i-self.track.start', async () => {
        await runISelf(['track', 'start']);
        vscode.window.showInformationMessage('i-self tracking started');
    });

    // Stop tracking command
    const stopTracking = vscode.commands.registerCommand('i-self.track.stop', async () => {
        await runISelf(['track', 'end']);
        vscode.window.showInformationMessage('i-self tracking stopped');
    });

    // Review code command
    const reviewCode = vscode.commands.registerCommand('i-self.review', async () => {
        const editor = vscode.window.activeTextEditor;
        if (!editor) {
            vscode.window.showWarningMessage('No active editor');
            return;
        }

        const code = editor.document.getText();
        const language = editor.document.languageId;
        
        const output = await runISelf(['review', 'code', '--code', code, '--language', language]);
        
        const panel = vscode.window.createWebviewPanel(
            'i-self-review',
            'i-self Code Review',
            vscode.ViewColumn.Two,
            {}
        );
        panel.webview.html = `
            <style>
                body { font-family: monospace; padding: 20px; }
                .critical { color: #d73a49; font-weight: bold; }
                .error { color: #cb2431; }
                .warning { color: #e36209; }
                .info { color: #6a737d; }
            </style>
            <pre>${output}</pre>
        `;
    });

    // Auto-save snippet on selection
    if (config.get<boolean>('snippets.autoSave', true)) {
        vscode.window.onDidChangeTextEditorSelection(async (event) => {
            if (event.textEditor.selection.isEmpty) return;
            
            const code = event.textEditor.document.getText(event.textEditor.selection);
            if (code.split('\n').length < 3) return; // Only save 3+ lines
            
            // Could implement auto-save here with user confirmation
        });
    }

    context.subscriptions.push(
        listSnippets,
        addSnippet,
        searchSnippets,
        showStatus,
        startTracking,
        stopTracking,
        reviewCode
    );
}

export function deactivate() {}