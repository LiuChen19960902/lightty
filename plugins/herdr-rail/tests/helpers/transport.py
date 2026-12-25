"""终端回归使用的 Herdr 与翻译适配器，只读写测试临时目录。"""
import json
import os
from pathlib import Path
import sys
import time

folder = Path(os.environ['RAIL_TEST_DIR'])


def context():
    return json.loads((folder / 'context.json').read_text())


def append(name, value):
    with (folder / name).open('a') as stream:
        stream.write(json.dumps(value, ensure_ascii=False) + '\n')


if sys.argv[1] == 'translate':
    text = sys.stdin.read()
    append('started.jsonl', {'text': text})
    while context().get('hold') and not (folder / 'release').exists():
        time.sleep(.02)
    print('English translation')
else:
    args = sys.argv[1:]
    state = context()
    if args[:2] == ['pane', 'current']:
        result = {'pane': state['panes'][state['focus']]}
    elif args[:2] == ['pane', 'get']:
        result = {'pane': state['panes'].get(args[2], {})}
    elif args[:2] == ['pane', 'process-info']:
        pane_id = args[-1] if args[-1] != 'process-info' else ''
        result = {'process_info': state.get('processes', {}).get(pane_id, {})}
    elif args[:2] == ['pane', 'list']:
        result = {'panes': list(state['panes'].values())}
    elif args[:2] == ['pane', 'send-text']:
        append('sent.jsonl', {'target': args[2], 'text': args[3]})
        result = {}
    else:
        raise SystemExit('未实现的测试命令：' + repr(args))
    print(json.dumps({'result': result}))
