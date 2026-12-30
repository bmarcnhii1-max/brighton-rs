import 'dart:io';

import 'package:brighton/desktop_guest.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('the Windows launcher takes precedence', () async {
    final command = await windowsPython(
      null,
      run: (name, args) async {
        expect(name, 'py');
        expect(args.first, '-3');
        return ProcessResult(1, 0, 'Python 3.11.0', '');
      },
    );
    expect(command, ['py', '-3']);
  });

  test('skip missing launchers and old interpreters', () async {
    final tried = <String>[];
    final command = await windowsPython(
      null,
      run: (name, args) async {
        tried.add(name);
        if (name == 'py') throw ProcessException(name, args, 'missing', 2);
        return ProcessResult(
          1,
          0,
          name == 'python' ? 'Python 3.10.9' : 'Python 3.13.1',
          '',
        );
      },
    );
    expect(tried, ['py', 'python', 'python3']);
    expect(command, ['python3']);
  });

  test('a broken override never silently selects another python', () async {
    const path = r'C:\Program Files\Python\python.exe';
    await expectLater(
      windowsPython(
        path,
        run: (name, args) async {
          expect(name, path);
          return ProcessResult(1, 1, '', 'not found');
        },
      ),
      throwsA(isA<MissingPython>()),
    );
  });

  test('store aliases without a version cannot start setup', () async {
    await expectLater(
      windowsPython(
        null,
        run: (name, args) async {
          return ProcessResult(1, 0, '', '');
        },
      ),
      throwsA(isA<MissingPython>()),
    );
  });
}
