"""Safe arithmetic for the terminal's calculator fallback (``2**10``, ``0xff ^ 3``)."""
import ast
import operator
import sys

sys.set_int_max_str_digits(10000)

SAFE_OPERATORS = {
    ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul,
    ast.Div: operator.truediv, ast.Mod: operator.mod, ast.Pow: operator.pow,
    ast.BitOr: operator.or_, ast.BitAnd: operator.and_, ast.BitXor: operator.xor,
    ast.LShift: operator.lshift, ast.RShift: operator.rshift,
    ast.Invert: operator.inv, ast.USub: operator.neg, ast.UAdd: operator.pos,
}


class CalcError(Exception):
    """A well-formed expression that couldn't be computed (too large, etc.)."""


def _eval(node):
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)) \
            and not isinstance(node.value, bool):
        return node.value
    if isinstance(node, ast.BinOp) and type(node.op) in SAFE_OPERATORS:
        left, right = _eval(node.left), _eval(node.right)
        if isinstance(node.op, (ast.Pow, ast.LShift)) and isinstance(right, int) \
                and abs(right) > 100_000 and abs(left) > 1:
            raise OverflowError
        return SAFE_OPERATORS[type(node.op)](left, right)
    if isinstance(node, ast.UnaryOp) and type(node.op) in SAFE_OPERATORS:
        return SAFE_OPERATORS[type(node.op)](_eval(node.operand))
    raise ValueError("Invalid operation")


def evaluate(expr: str):
    """Return the value of ``expr``, or None when it isn't arithmetic.

    Raises CalcError for arithmetic that can't be completed.
    """
    try:
        tree = ast.parse(expr.strip(), mode="eval")
    except (SyntaxError, ValueError) as e:
        if "Exceeds the limit" in str(e):
            raise CalcError("Input rejected. Integer too large, exceeds system conversion limits.")
        return None
    try:
        result = _eval(tree.body)
        str(result)  # trip the int->str digit limit here, not later
        return result
    except ZeroDivisionError:
        raise CalcError("Division by zero.")
    except OverflowError:
        raise CalcError("Calculation resulted in a number too large to handle.")
    except ValueError as e:
        if "Exceeds the limit" in str(e):
            raise CalcError("Calculation resulted in an integer too large to handle.")
        return None
    except (TypeError, MemoryError):
        raise CalcError("Calculation resulted in a number too large to handle.")
